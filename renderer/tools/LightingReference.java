// Offline reference for core/src/mesher/light/tests.rs. Run with the same
// verified release client and class path as BlockRegistry.java.
import com.mojang.blaze3d.vertex.QuadInstance;
import java.lang.reflect.Proxy;
import java.util.Set;
import net.minecraft.SharedConstants;
import net.minecraft.client.renderer.FaceInfo;
import net.minecraft.client.renderer.block.BlockAndTintGetter;
import net.minecraft.client.renderer.block.BlockModelLighter;
import net.minecraft.client.resources.model.geometry.BakedQuad;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.server.Bootstrap;
import net.minecraft.util.LightCoordsUtil;
import net.minecraft.world.level.CardinalLighting;
import net.minecraft.world.level.LightLayer;
import net.minecraft.world.level.block.Blocks;
import org.joml.Vector3f;

public class LightingReference {
    static final Set<BlockPos> stone = Set.of(
        new BlockPos(-1, 1, 0), new BlockPos(1, 0, -1), new BlockPos(0, 1, -1),
        new BlockPos(-1, 2, 0), new BlockPos(0, 2, -1));

    static BlockAndTintGetter world() {
        return (BlockAndTintGetter) Proxy.newProxyInstance(LightingReference.class.getClassLoader(),
            new Class<?>[] { BlockAndTintGetter.class }, (self, method, args) -> {
                if (method.getName().equals("cardinalLighting")) return CardinalLighting.DEFAULT;
                var p = (BlockPos) args[args.length - 1];
                if (method.getName().equals("getBlockState")) {
                    return (p.equals(BlockPos.ZERO) ? Blocks.STONE_BRICK_STAIRS :
                        stone.contains(p) ? Blocks.STONE : Blocks.AIR).defaultBlockState();
                }
                if (!method.getName().equals("getBrightness")) throw new AssertionError(method);
                if (stone.contains(p)) return 0;
                int x = p.getX(), y = p.getY(), z = p.getZ();
                return args[0] == LightLayer.SKY ? 6 + 2*x + 3*y + z : 7 - x - y + 2*z;
            });
    }

    static void sample(BlockAndTintGetter world, Direction face, Vector3f from, Vector3f to) {
        var vertices = new Vector3f[4];
        for (int i = 0; i < 4; i++) vertices[i] = FaceInfo.fromFacing(face).getVertexInfo(i).select(from, to);
        var material = new BakedQuad.MaterialInfo(null, null, null, null, null, -1, null, 0);
        var quad = new BakedQuad(vertices[0], vertices[1], vertices[2], vertices[3], 0, 0, 0, 0, face, material);
        var output = new QuadInstance();
        new BlockModelLighter().prepareQuadAmbientOcclusion(world, world.getBlockState(BlockPos.ZERO), BlockPos.ZERO, quad, output);
        for (int i = 0; i < 4; i++) {
            var v = vertices[i];
            int light = output.getLightCoords(i);
            System.out.printf("%s %.1f %.1f %.1f  %d %d %d%n", face, v.x, v.y, v.z,
                output.getBrightness(i), LightCoordsUtil.smoothSky(light), LightCoordsUtil.smoothBlock(light));
        }
    }

    public static void main(String[] args) {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var level = world();
        sample(level, Direction.UP, new Vector3f(), new Vector3f(1, .5f, 1));
        var from = new Vector3f(.5f, .5f, 0);
        var to = new Vector3f(1, 1, 1);
        for (var face : Direction.values()) if (face != Direction.DOWN) sample(level, face, from, to);
    }
}
