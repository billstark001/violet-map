/*
 * Offline, headless extraction from the pinned Java client. Run in a scratch
 * directory with its launcher libraries, see data/README.md. No save is loaded.
 */
import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.mojang.blaze3d.vertex.PoseStack;
import com.mojang.math.Axis;
import com.mojang.math.Transformation;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.*;
import java.util.stream.Collectors;
import net.minecraft.SharedConstants;
import net.minecraft.client.model.geom.*;
import net.minecraft.client.model.object.banner.BannerFlagModel;
import net.minecraft.client.model.object.book.BookModel;
import net.minecraft.client.model.object.skull.SkullModelBase;
import net.minecraft.client.model.object.statue.CopperGolemStatueModel;
import net.minecraft.client.renderer.Sheets;
import net.minecraft.client.renderer.blockentity.*;
import net.minecraft.client.renderer.blockentity.state.ChestRenderState.ChestMaterialType;
import net.minecraft.client.resources.DefaultPlayerSkin;
import net.minecraft.client.resources.model.sprite.SpriteId;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.resources.Identifier;
import net.minecraft.server.Bootstrap;
import net.minecraft.util.Unit;
import net.minecraft.world.entity.animal.golem.CopperGolemOxidationLevels;
import net.minecraft.world.level.block.*;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.entity.ConduitBlockEntity;
import net.minecraft.world.level.block.state.properties.*;
import org.joml.Vector3f;

import static net.minecraft.client.model.geom.ModelLayers.*;
import static net.minecraft.core.Direction.SOUTH;

/** One model per distinct pose. Skins and rotations are late-bound by block state. */
class StaticModels {
    private final EntityModelSet layers = EntityModelSet.vanilla();
    private final Map<String, List<Part>> blocks = new TreeMap<>();
    private final Map<String, List<String>> models = new TreeMap<>();
    private final Gson json = new GsonBuilder().disableHtmlEscaping().create();
    private static final String FOLDER = "violet_map/block_entity/";

    record Frame(List<String> materials, int active, int hunting) {}
    record Part(String model, String texture, String when, String rotation, Integer color, Boolean overlay,
                Frame frame, Integer minFrame, Integer maxFrame) {}

    void add(Block block, String name, Object skin, String when, String rotation, Integer color, boolean overlay) {
        if (!models.containsKey(name)) throw new IllegalArgumentException(name);
        Identifier id = skin instanceof SpriteId sprite ? sprite.texture() : (Identifier) skin;
        String texture = id.toString().replace(":textures/", ":").replace(".png", "");
        if (getClass().getResource("/assets/" + texture.replace(":", "/textures/") + ".png") == null)
            throw new IllegalStateException("Missing client sprite " + texture);
        String key = BuiltInRegistries.BLOCK.getKey(block).toString();
        blocks.computeIfAbsent(key, k -> new ArrayList<>()).add(
            new Part("minecraft:" + FOLDER + name, texture, when, rotation, color, overlay ? true : null, null, null, null));
    }

    void part(Block block, String name, Object skin, String when, String rotation) {
        add(block, name, skin, when, rotation, null, false);
    }

    static String value(float f) {
        if (!Float.isFinite(f)) throw new IllegalArgumentException("Invalid vertex");
        return Integer.toString(Math.round(f * 65536f));
    }

    // Client polygons have outward positive winding. Terrain quads carry the
    // opposite winding. Cull zero-area edges of flat pages, chains and faces.
    void geometry(String name, ModelPart root, PoseStack stack) {
        var faces = new TreeMap<String, String>();
        root.visit(stack, (pose, path, index, cube) -> {
            int face = 0;
            for (var polygon : cube.polygons) {
                var v = polygon.vertices();
                Vector3f[] p = new Vector3f[4];
                for (int i = 0; i < 4; ++i)
                    p[i] = pose.pose().transformPosition(v[i].worldX(), v[i].worldY(), v[i].worldZ(), new Vector3f());
                var normal = new Vector3f(p[1]).sub(p[0]).cross(new Vector3f(p[3]).sub(p[0]));
                if (normal.lengthSquared() < 1e-16f) continue;
                if (normal.dot(pose.normal().transform(polygon.normal(), new Vector3f())) < 0)
                    throw new IllegalStateException("Reflected model " + name);
                var row = new StringJoiner(",", "[", "]");
                // Each face is a parallelogram. Emit the origin and its two
                // adjacent vertices in 16.16 block and sprite coordinates.
                for (int i : new int[]{0, 3, 1}) {
                    row.add(value(p[i].x)).add(value(p[i].y)).add(value(p[i].z));
                    row.add(value(v[i].u())).add(value(v[i].v()));
                }
                faces.put(path + ":" + index + ":" + face++, row.toString());
            }
        });
        if (faces.isEmpty()) throw new IllegalStateException("Empty layer " + name);
        models.put(name, new ArrayList<>(faces.values()));
    }

    void geometry(String name, ModelPart root, Transformation transform) {
        var stack = new PoseStack();
        stack.mulPose(transform);
        geometry(name, root, stack);
    }

    void layer(String name, ModelLayerLocation location, Transformation transform) {
        if (!models.containsKey(name)) geometry(name, layers.bakeLayer(location), transform);
    }

    void sign(SignBlock sign) {
        var wood = sign.type();
        if (sign instanceof HangingSignBlock) {
            var skin = Sheets.getHangingSignSprite(wood);
            var poses = HangingSignRenderer.TRANSFORMATIONS;
            for (var type : HangingSignBlock.Attachment.values()) {
                boolean wall = type == HangingSignBlock.Attachment.WALL;
                if (wall != (sign instanceof WallHangingSignBlock)) continue;
                String name = "hanging_sign_" + type.getSerializedName();
                layer(name, createHangingSignModelName(wood, type),
                    (wall ? poses.wallTransformation(SOUTH) : poses.freeTransformations(0)).body());
                boolean single = type == HangingSignBlock.Attachment.CEILING_MIDDLE;
                part(sign, name, skin, wall ? null : "attached=" + single, wall ? "facing" : "rotation");
            }
        } else {
            var poses = StandingSignRenderer.TRANSFORMATIONS;
            boolean wall = sign instanceof WallSignBlock;
            String name = wall ? "sign_wall" : "sign_standing";
            layer(name, wall ? createWallSignModelName(wood) : createStandingSignModelName(wood),
                (wall ? poses.wallTransformation(SOUTH) : poses.freeTransformations(0)).body());
            part(sign, name, Sheets.getSignSprite(wood), null, wall ? "facing" : "rotation");
        }
    }

    void chest(AbstractChestBlock<?> block) throws Exception {
        var state = block.defaultBlockState();
        var material = ChestRenderer.class.getDeclaredMethod("getChestMaterial", BlockEntity.class, boolean.class);
        material.setAccessible(true);
        // Seasonal skins and lid animation are disabled for deterministic maps.
        var type = (ChestMaterialType) material.invoke(null, block.newBlockEntity(BlockPos.ZERO, state), false);
        boolean split = state.hasProperty(ChestBlock.TYPE);
        for (ChestType side : ChestType.values()) {
            if (!split && side != ChestType.SINGLE) continue;
            String name = side == ChestType.SINGLE ? "chest" : "chest_" + side.getSerializedName();
            layer(name, ChestRenderer.LAYERS.select(side), ChestRenderer.modelTransformation(SOUTH));
            part(block, name, Sheets.chooseSprite(type, side), split ? "type=" + side.getSerializedName() : null, "facing");
        }
    }

    void banner(AbstractBannerBlock block) {
        boolean wall = block instanceof WallBannerBlock;
        String rotation = wall ? "facing" : "rotation";
        String name = wall ? "banner_wall" : "banner";
        var poses = BannerRenderer.TRANSFORMATIONS;
        var transform = wall ? poses.wallTransformation(SOUTH) : poses.freeTransformations(0);
        layer(name, wall ? WALL_BANNER : STANDING_BANNER, transform);
        var flag = new BannerFlagModel(layers.bakeLayer(wall ? WALL_BANNER_FLAG : STANDING_BANNER_FLAG));
        flag.setupAnim(0f);
        geometry(name + "_flag", flag.root(), transform);
        part(block, name, Sheets.BANNER_BASE, null, rotation);
        add(block, name + "_flag", Sheets.BANNER_PATTERN_BASE, null, rotation,
            block.getColor().getTextureDiffuseColor() & 0xffffff, false);
    }

    void skull(AbstractSkullBlock block) throws Exception {
        var field = SkullBlockRenderer.class.getDeclaredField("SKIN_BY_TYPE");
        field.setAccessible(true);
        var skin = ((Map<?, ?>) field.get(null)).get(block.getType());
        if (skin == null) skin = DefaultPlayerSkin.getDefaultTexture();
        boolean wall = block instanceof WallSkullBlock;
        var poses = SkullBlockRenderer.TRANSFORMATIONS;
        var model = SkullBlockRenderer.createModel(layers, block.getType());
        model.setupAnim(new SkullModelBase.State());
        String name = BuiltInRegistries.BLOCK.getKey(block).getPath();
        geometry(name, model.root(), wall ? poses.wallTransformation(SOUTH) : poses.freeTransformations(0));
        part(block, name, skin, null, wall ? "facing" : "rotation");
    }

    void statue(CopperGolemStatueBlock block) {
        var skin = CopperGolemOxidationLevels.getOxidationLevel(block.getWeatheringState()).texture();
        for (var pose : CopperGolemStatueBlock.Pose.values()) {
            var location = switch (pose) {
                case STANDING -> COPPER_GOLEM;
                case RUNNING -> COPPER_GOLEM_RUNNING;
                case SITTING -> COPPER_GOLEM_SITTING;
                case STAR -> COPPER_GOLEM_STAR;
            };
            var statue = new CopperGolemStatueModel(layers.bakeLayer(location));
            statue.setupAnim(Unit.INSTANCE);
            String name = "golem_" + pose.getSerializedName();
            geometry(name, statue.root(), CopperGolemStatueBlockRenderer.modelTransformation(SOUTH));
            part(block, name, skin, CopperGolemStatueBlock.POSE.getName() + "=" + pose.getSerializedName(), "facing");
        }
    }

    // The two book renderers apply their transforms in submit(), outside the
    // layer. Sample the lectern pose and the idle closed book at tick zero.
    void book(boolean lectern) throws Exception {
        var stack = new PoseStack();
        var model = new BookModel(layers.bakeLayer(BOOK));
        if (lectern) {
            var state = LecternRenderer.class.getDeclaredField("BOOK_STATE");
            state.setAccessible(true);
            model.setupAnim((BookModel.State) state.get(null));
            stack.translate(.5f, 1.0625f, .5f);
            stack.mulPose(Axis.YP.rotationDegrees(-SOUTH.getClockWise().toYRot()));
            stack.mulPose(Axis.ZP.rotationDegrees(67.5f));
            stack.translate(0f, -.125f, 0f);
        } else {
            model.setupAnim(BookModel.State.forAnimation(0, 0, 0, 0));
            stack.translate(.5f, .85f, .5f);
            stack.mulPose(Axis.ZP.rotationDegrees(80f));
        }
        String name = lectern ? "lectern_book" : "enchanting_book";
        geometry(name, model.root(), stack);
        add(lectern ? Blocks.LECTERN : Blocks.ENCHANTING_TABLE, name, EnchantTableRenderer.BOOK_TEXTURE,
            lectern ? "has_book=true" : null, lectern ? "facing" : null, null, true);
    }

    void portal(boolean gateway) {
        var directions = gateway ? EnumSet.allOf(Direction.class) : EnumSet.of(Direction.UP, Direction.DOWN);
        var cube = new ModelPart.Cube(0, 0, 0, 0, 0, 16, 16, 16, 0, 0, 0, false, 64, 32, directions);
        String name = gateway ? "gateway" : "portal";
        geometry(name, new ModelPart(List.of(cube), Map.of()),
            gateway ? Transformation.IDENTITY : TheEndPortalRenderer.TRANSFORMATION);
        part(gateway ? Blocks.END_GATEWAY : Blocks.END_PORTAL, name, AbstractEndPortalRenderer.END_PORTAL_LOCATION, null, null);
    }

    static Object conduitProperty(String key) throws Exception {
        var field = ConduitBlockEntity.class.getDeclaredField(key);
        field.setAccessible(true);
        return field.get(null);
    }

    void conduit() throws Exception {
        // This release defines the frame membership in code. Its sorted
        // contents also match the 26.4.1 conduit_effect_block data tag.
        var materials = Arrays.stream((Block[]) conduitProperty("VALID_BLOCKS"))
            .map(block -> BuiltInRegistries.BLOCK.getKey(block).toString()).sorted().toList();
        int active = (int) conduitProperty("MIN_ACTIVE_SIZE");
        int hunting = (int) conduitProperty("MIN_KILL_SIZE");
        layer("conduit", CONDUIT_SHELL, ConduitRenderer.DEFAULT_TRANSFORMATION);
        layer("conduit_cage", CONDUIT_CAGE, ConduitRenderer.DEFAULT_TRANSFORMATION);
        var eye = new PoseStack();
        eye.mulPose(ConduitRenderer.DEFAULT_TRANSFORMATION);
        eye.scale(2f / 3, -2f / 3, -2f / 3);
        geometry("conduit_eye", layers.bakeLayer(CONDUIT_EYE), eye);
        var key = BuiltInRegistries.BLOCK.getKey(Blocks.CONDUIT).toString();
        var frame = new Frame(materials, active, hunting);
        blocks.put(key, List.of(
            new Part("minecraft:" + FOLDER + "conduit", ConduitRenderer.SHELL_TEXTURE.texture().toString(),
                null, null, null, null, frame, null, active - 1),
            new Part("minecraft:" + FOLDER + "conduit_cage", ConduitRenderer.ACTIVE_SHELL_TEXTURE.texture().toString(),
                null, null, null, null, null, active, null),
            new Part("minecraft:" + FOLDER + "conduit_eye", ConduitRenderer.CLOSED_EYE_TEXTURE.texture().toString(),
                null, null, null, null, null, active, hunting - 1),
            new Part("minecraft:" + FOLDER + "conduit_eye", ConduitRenderer.OPEN_EYE_TEXTURE.texture().toString(),
                null, null, null, null, null, hunting, null)));
    }

    void extract() throws Exception {
        for (Block b : BuiltInRegistries.BLOCK) {
            if (b instanceof AbstractChestBlock<?> chest) chest(chest);
            if (b instanceof SignBlock s) sign(s);
            if (b instanceof AbstractSkullBlock s) skull(s);
            if (b instanceof AbstractBannerBlock banner) banner(banner);
            if (b instanceof CopperGolemStatueBlock c) statue(c);
            if (b instanceof BedBlock bed) {
                layer("bed_head", BED_HEAD, BedRenderer.modelTransform(SOUTH));
                layer("bed_foot", BED_FOOT, BedRenderer.modelTransform(SOUTH));
                part(b, "bed_head", Sheets.getBedSprite(bed.getColor()), "part=head", "facing");
                part(b, "bed_foot", Sheets.getBedSprite(bed.getColor()), "part=foot", "facing");
            }
            if (b instanceof ShulkerBoxBlock shulker) {
                for (var dir : Direction.values()) {
                    String name = "shulker_" + dir.getSerializedName();
                    layer(name, SHULKER_BOX, ShulkerBoxRenderer.modelTransform(dir));
                    var skin = shulker.getColor() == null ? Sheets.DEFAULT_SHULKER_TEXTURE_LOCATION : Sheets.getShulkerBoxSprite(shulker.getColor());
                    part(b, name, skin, "facing=" + dir.getSerializedName(), null);
                }
            }
        }
        layer("pot", DECORATED_POT_BASE, DecoratedPotRenderer.modelTransformation(SOUTH));
        layer("pot_sides", DECORATED_POT_SIDES, DecoratedPotRenderer.modelTransformation(SOUTH));
        part(Blocks.DECORATED_POT, "pot", Sheets.DECORATED_POT_BASE, null, "facing");
        part(Blocks.DECORATED_POT, "pot_sides", Sheets.DECORATED_POT_SIDE, null, "facing");
        conduit();
        layer("bell", BELL, Transformation.IDENTITY);
        add(Blocks.BELL, "bell", BellRenderer.BELL_TEXTURE, null, null, null, true);
        book(true);
        book(false);
        portal(true);
        portal(false);
    }

    void write(Path root) throws IOException {
        Path dir = Files.createDirectories(root.resolve("models/" + FOLDER));
        for (var entry : models.entrySet()) {
            String faces = String.join(",\n    ", entry.getValue());
            Files.writeString(dir.resolve(entry.getKey() + ".json"), "{\n  \"quads\": [\n    " + faces + "\n  ]\n}\n");
        }
        Path registrations = Files.createDirectories(root.resolve("violet_map")).resolve("renderers.json");
        Files.writeString(registrations, "{\n  \"blocks\": {\n" +
            blocks.entrySet().stream().map(e -> "    \"" + e.getKey() + "\": " + json.toJson(e.getValue()))
                .collect(Collectors.joining(",\n")) + "\n  }\n}\n");
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var generator = new StaticModels();
        generator.extract();
        generator.write(Path.of(args[0]));
    }
}
