// Offline generator. Only run with a verified release client and its launcher libraries.
import java.lang.reflect.Proxy;
import java.nio.file.*;
import java.util.*;
import java.util.stream.Collectors;
import net.minecraft.SharedConstants;
import net.minecraft.client.color.block.BlockColors;
import net.minecraft.client.renderer.BiomeColors;
import net.minecraft.client.renderer.block.BlockAndTintGetter;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.BlockTags;
import net.minecraft.tags.TagLoader;
import net.minecraft.world.level.DryFoliageColor;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.block.*;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.Property;
import net.minecraft.world.level.material.Fluids;

public class BlockRegistry {
    // Bootstrap creates the block registry but does not bind data-pack
    // tags. Let the client resolve nested tags from its own bundled data.
    static Set<Block> flowBlockers() {
        try (var data = new MultiPackResourceManager(PackType.SERVER_DATA,
                List.of(ServerPacksSource.createVanillaPackSource().fullResources()))) {
            var loader = new TagLoader<>(TagLoader.ElementLookup.fromFrozenRegistry(BuiltInRegistries.BLOCK),
                "tags/block");
            var tag = loader.build(loader.load(data)).get(BlockTags.BLOCKS_FLUID_FLOW.location());
            if (tag == null || tag.isEmpty()) throw new IllegalStateException("missing blocks_fluid_flow");
            return tag.stream().map(holder -> holder.value()).collect(Collectors.toSet());
        }
    }

    // Detect which biome resolver a tint uses, even when the first layer
    // is blank. Constants come directly from colorInWorld. Power- and
    // age-dependent colors are evaluated by the renderer's tint functions.
    static String tint(BlockState state, BlockColors colors, BlockAndTintGetter world) {
        for (var source : colors.getTintSources(state)) {
            int color = source.colorInWorld(state, world, BlockPos.ZERO);
            if (color == 1) return "grass";
            if (color == 2) return "foliage";
            if (color == 3) return "water";
            if (color == -1) continue;
            for (var property : source.relevantProperties()) {
                if (property.getName().equals("power")) return "redstone";
                if (property.getName().equals("age")) return "stem";
                throw new IllegalStateException(state.toString());
            }
            return "#" + Integer.toHexString(color & 0xffffff);
        }
        return "none";
    }

    static <T extends Comparable<T>> String value(BlockState s, Property<T> p) {
        return p.getName() + "=" + p.getName(s.getValue(p));
    }

    static String key(BlockState s, Collection<Property<?>> keys) {
        return keys.stream().map(p -> value(s, p)).collect(Collectors.joining(","));
    }

    static String lighting(BlockState s) {
        var world = EmptyBlockGetter.INSTANCE;
        var pos = BlockPos.ZERO;
        int flags = (s.isSolidRender() ? 1 : 0) | (s.isLightPermeable() ? 2 : 0)
            | (s.isCollisionShapeFullBlock(world, pos) ? 4 : 0) | (s.emissiveRendering() ? 8 : 0);
        return s.getLightEmission() + "/" + s.getLightDampening() + "/" + flags + "/" + s.getShadeBrightness(world, pos);
    }

    // Remove properties that cannot affect lighting. A facing or shape with
    // dozens of possible combinations usually contributes no additional data.
    static String rules(Block b) {
        var states = b.getStateDefinition().getPossibleStates();
        String base = lighting(b.defaultBlockState());
        var table = new LinkedHashMap<BlockState, String>();
        for (var s : states) table.put(s, lighting(s));
        if (table.values().stream().allMatch(base::equals)) return base;
        var keys = new ArrayList<>(b.defaultBlockState().getProperties());
        for (var p : List.copyOf(keys)) {
            if (states.stream().allMatch(s -> table.get(s).equals(table.get(s.cycle(p))))) keys.remove(p);
        }
        var cases = new TreeSet<String>();
        table.forEach((s, props) -> {
            if (!props.equals(base)) cases.add(key(s, keys) + ":" + props);
        });
        return base + ";" + String.join(";", cases);
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var flowBlockers = flowBlockers();
        var lines = new ArrayList<String>();
        var colors = BlockColors.createDefault();
        var world = (BlockAndTintGetter)Proxy.newProxyInstance(BlockRegistry.class.getClassLoader(),
            new Class<?>[]{BlockAndTintGetter.class}, (self, method, values) -> {
                if (!method.getName().equals("getBlockTint")) throw new IllegalStateException(method.toString());
                var resolver = values[1];
                if (resolver == BiomeColors.GRASS_COLOR_RESOLVER) return 1;
                if (resolver == BiomeColors.FOLIAGE_COLOR_RESOLVER) return 2;
                if (resolver == BiomeColors.WATER_COLOR_RESOLVER) return 3;
                if (resolver == BiomeColors.DRY_FOLIAGE_COLOR_RESOLVER) return DryFoliageColor.FOLIAGE_DRY_DEFAULT;
                throw new IllegalStateException(resolver.toString());
            });
        lines.add("# name\tlayer\tsolid[/blocks_fluid_flow]\twater_overlay\talways_wet\tlighting\tdefaults\tcull_same\ttint");
        for (var b : BuiltInRegistries.BLOCK) {
            var s = b.defaultBlockState();
            String props = key(s, s.getProperties());
            boolean overlay = b instanceof HalfTransparentBlock || b instanceof LeavesBlock;
            boolean wet = !(b instanceof LiquidBlock) && b.getStateDefinition().getPossibleStates().stream()
                .allMatch(t -> t.getFluidState().isSourceOfType(Fluids.WATER));
            String layer = b instanceof HalfTransparentBlock ? "translucent" : s.canOcclude() ? "opaque" : "cutout";
            boolean cull = Arrays.stream(Direction.values()).allMatch(d -> s.skipRendering(s, d));
            boolean solid = s.isSolid();
            boolean blocksFlow = flowBlockers.contains(b);
            String fluidFlags = solid ? "1" : "0";
            if (blocksFlow != solid) fluidFlags += blocksFlow ? "/1" : "/0";
            lines.add(String.join("\t", BuiltInRegistries.BLOCK.getKey(b).getPath(), layer,
                fluidFlags, overlay ? "1" : "0", wet ? "1" : "0",
                rules(b), props.isEmpty() ? "-" : props, cull ? "1" : "0", tint(s, colors, world)));
        }
        Files.writeString(Path.of(args[0]), String.join("\n", lines) + "\n");
    }
}
