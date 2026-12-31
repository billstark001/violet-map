import java.io.BufferedReader;
import java.io.BufferedWriter;
import java.io.IOException;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Locale;

import net.minecraft.SharedConstants;
import net.minecraft.core.HolderLookup;
import net.minecraft.core.registries.Registries;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.level.biome.Climate;
import net.minecraft.world.level.biome.MultiNoiseBiomeSource;
import net.minecraft.world.level.biome.MultiNoiseBiomeSourceParameterLists;
import net.minecraft.world.level.levelgen.NoiseGeneratorSettings;
import net.minecraft.world.level.levelgen.NoiseRouterData;
import net.minecraft.world.level.levelgen.RandomState;
import net.minecraft.world.level.levelgen.densityfunction.DensitySampler;
import net.minecraft.world.level.levelgen.densityfunction.SamplerContext;

/** Offline density estimates for the vanilla Overworld. No chunks are generated. */
public final class SurfaceProbe {
    private static final SamplerContext CONTEXT = SamplerContext.EMPTY_UNCACHED;
    private static final int MIN_Y = -64;
    private static final int TOP = 320;
    private static final int SEA = 62;
    private static final int STEP = 8;
    private static final int HEADROOM = 24;
    private static volatile int guard;

    private record Point(int x, int z) {}

    private final DensitySampler preliminary;
    private final DensitySampler slope;
    private final DensitySampler density;
    private final DensitySampler depth;
    private final MultiNoiseBiomeSource biomes;
    private final Climate.Sampler climate;

    private SurfaceProbe(long seed, HolderLookup.Provider db, String mode) {
        var settings = db.lookupOrThrow(Registries.NOISE_SETTINGS)
            .getOrThrow(NoiseGeneratorSettings.OVERWORLD).value();
        var shape = settings.noiseSettings();
        if (settings.seaLevel() - 1 != SEA || shape.minY() != MIN_Y || shape.height() != TOP - MIN_Y) {
            throw new IllegalStateException("Unexpected Overworld height or sea level");
        }
        var state = RandomState.createForTesting(db.lookupOrThrow(Registries.NOISE), seed, settings);
        var registry = db.lookupOrThrow(Registries.DENSITY_FUNCTION);
        var functions = NoiseRouterData.OVERWORLD_FUNCTIONS;
        boolean compare = mode.equals("evaluate") || mode.equals("benchmark");
        depth = compare ? state.getSampler(settings.noiseRouter().depth()) : null;
        preliminary = state.getSampler(registry.getOrThrow(functions.preliminarySurfaceLevel()).value());
        slope = mode.equals("final") ? null : state.getSampler(registry.getOrThrow(functions.slopedCheese()).value());
        density = mode.equals("slope") ? null : state.getSampler(settings.noiseRouter().finalDensity());
        biomes = MultiNoiseBiomeSource.createFromPreset(db.lookupOrThrow(Registries.MULTI_NOISE_BIOME_SOURCE_PARAMETER_LIST)
            .getOrThrow(MultiNoiseBiomeSourceParameterLists.OVERWORLD));
        climate = state.createClimateSampler(CONTEXT);
    }

    private static float sample(DensitySampler sampler, Point p, int y) {
        float value = sampler.sampleValue(CONTEXT, p.x, y, p.z);
        if (!Float.isFinite(value)) throw new IllegalStateException("Non-finite density at " + p + ", y=" + y);
        return value;
    }

    private int hint(Point p) {
        return Math.round(sample(preliminary, p, 0));
    }

    // Bracket the first positive sample below air. Thin or isolated caps can be
    // missed by this lattice. Never substitute the world floor for a failed search.
    private static int cross(DensitySampler sampler, Point p, int hint) {
        int y = Math.clamp(Math.ceilDiv((long) hint + HEADROOM, STEP) * STEP, MIN_Y, TOP);
        float above = sample(sampler, p, y);
        while (above > 0 && y < TOP) {
            y += STEP;
            above = sample(sampler, p, y);
        }
        if (above > 0) throw new IllegalStateException("No non-positive density above the surface at " + p);
        while (y > MIN_Y) {
            y -= STEP;
            float below = sample(sampler, p, y);
            if (below > 0) {
                int offset = (int) Math.floor((double) STEP * below / (below - above));
                return y + Math.min(STEP - 1, offset);
            }
            above = below;
        }
        throw new IllegalStateException("No positive density down to the world floor at " + p);
    }

    private String biome(Point p, int ground) {
        var sample = climate.sample(p.x >> 2, Math.max(ground, SEA) >> 2, p.z >> 2);
        return biomes.getNoiseBiome(sample).getRegisteredName().replace("minecraft:", "");
    }

    private void writePoints(Point[] points, BufferedWriter out, DensitySampler sampler) throws IOException {
        out.write("x,z,ground,biome\n");
        for (Point p : points) {
            int ground = cross(sampler, p, hint(p));
            out.write(p.x + "," + p.z + "," + ground + "," + biome(p, ground) + "\n");
        }
    }

    private void evaluate(Point[] points, BufferedWriter out, SurfaceProbe control) throws IOException {
        out.write("x,z,macro,pre,slope,density,wrong,biome\n");
        for (Point p : points) {
            int macro = Math.round(sample(depth, p, 0) * 128);
            int pre = hint(p);
            int ground = cross(slope, p, pre);
            int fine = cross(density, p, pre);
            int wrong = cross(control.slope, p, control.hint(p));
            out.write(p.x + "," + p.z + "," + macro + "," + pre + "," + ground + ","
                + fine + "," + wrong + "," + biome(p, ground) + "\n");
        }
    }

    private void benchmark(Point[] points, BufferedWriter out) throws IOException {
        String[] routes = {"macro", "slope", "density", "slopeBiome"};
        var results = new StringBuilder("route,round,ms,samples\n");
        for (int round = 0; round < 10; round++) {
            for (int j = 0; j < routes.length; j++) {
                int mode = (round + j) % routes.length;
                long start = System.nanoTime();
                int tally = 0;
                for (Point p : points) {
                    int height = mode == 0 ? Math.round(sample(depth, p, 0) * 128)
                        : cross(mode == 2 ? density : slope, p, hint(p));
                    tally += height;
                    if (mode == 3) tally += biome(p, height).length();
                }
                guard = tally;
                double ms = (System.nanoTime() - start) * 1e-6;
                if (round >= 3) results.append(routes[mode]).append(',').append(round)
                    .append(',').append(ms).append(',').append(points.length).append('\n');
            }
        }
        out.write(results.toString());
    }

    private static long readSeed() throws IOException {
        String line = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8)).readLine();
        String text = line == null ? "" : line.strip();
        if (text.matches("[+-]?[0-9]+")) {
            try {
                return Long.parseLong(text);
            } catch (NumberFormatException ignored) {
                // The parser's exception includes the supplied value. Never forward it.
            }
        }
        throw new IllegalArgumentException("Expected a signed 64-bit decimal integer on stdin");
    }

    private static Point[] readPoints(Path input) throws IOException {
        var points = new ArrayList<Point>();
        try (var reader = Files.newBufferedReader(input)) {
            for (String line; (line = reader.readLine()) != null;) {
                int comma = line.indexOf(',');
                try {
                    if (comma < 0) throw new NumberFormatException();
                    points.add(new Point(Integer.parseInt(line, 0, comma, 10),
                        Integer.parseInt(line, comma + 1, line.length(), 10)));
                } catch (NumberFormatException ignored) {
                    throw new IllegalArgumentException("Expected integer x,z at line " + (points.size() + 1));
                }
            }
        }
        if (points.isEmpty()) throw new IllegalArgumentException("Empty coordinate list");
        return points.toArray(Point[]::new);
    }

    public static void main(String[] args) throws IOException {
        if (args.length != 3 || !args[0].matches("slope|final|evaluate|benchmark")) {
            throw new IllegalArgumentException("Usage: SurfaceProbe <slope|final|evaluate|benchmark> <input> <output>");
        }
        String mode = args[0];
        long seed = readSeed();
        Path input = Path.of(args[1]);
        Path output = Path.of(args[2]);
        if (Files.exists(output) && Files.isSameFile(input, output)) {
            throw new IllegalArgumentException("Input and output must be different files");
        }
        Point[] points = readPoints(input);
        long start = System.nanoTime();
        SharedConstants.tryDetectVersion();
        if (!SharedConstants.getCurrentVersion().id().equals("26.4.1")) {
            throw new IllegalStateException("Expected Minecraft Java Edition 26.4.1");
        }
        Bootstrap.bootStrap();
        var db = VanillaRegistries.createWorldLookup();
        var probe = new SurfaceProbe(seed, db, mode);
        if (mode.equals("benchmark")) {
            System.err.printf(Locale.ROOT, "initMs=%.3f%n", (System.nanoTime() - start) * 1e-6);
        }
        try (var out = Files.newBufferedWriter(output)) {
            switch (mode) {
                case "slope" -> probe.writePoints(points, out, probe.slope);
                case "final" -> probe.writePoints(points, out, probe.density);
                case "evaluate" -> probe.evaluate(points, out, new SurfaceProbe(seed ^ 0x5a5a5a5aL, db, "slope"));
                case "benchmark" -> probe.benchmark(points, out);
            }
        }
    }
}
