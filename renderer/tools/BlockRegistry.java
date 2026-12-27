// Offline generator. Only run with a verified release client and its launcher libraries.
import java.nio.file.*;
import java.util.*;
import java.util.stream.Collectors;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.block.*;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.Property;
import net.minecraft.world.level.material.Fluids;

public class BlockRegistry {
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
        var lines = new ArrayList<String>();
        lines.add("# name\tlayer\tsolid\twater_overlay\talways_wet\tlighting\tdefaults");
        for (var b : BuiltInRegistries.BLOCK) {
            var s = b.defaultBlockState();
            String props = key(s, s.getProperties());
            boolean overlay = b instanceof HalfTransparentBlock || b instanceof LeavesBlock;
            boolean wet = !(b instanceof LiquidBlock) && b.getStateDefinition().getPossibleStates().stream()
                .allMatch(t -> t.getFluidState().isSourceOfType(Fluids.WATER));
            String layer = b instanceof HalfTransparentBlock ? "translucent" : s.canOcclude() ? "opaque" : "cutout";
            lines.add(String.join("\t", BuiltInRegistries.BLOCK.getKey(b).getPath(), layer,
                s.isSolid() ? "1" : "0", overlay ? "1" : "0", wet ? "1" : "0",
                rules(b), props.isEmpty() ? "-" : props));
        }
        Files.write(Path.of(args[0]), lines);
    }
}
