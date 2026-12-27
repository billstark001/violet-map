// Offline global defaults. Dimension and biome JSON only contain overrides.
import java.nio.file.*;
import java.util.*;
import net.minecraft.SharedConstants;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.attribute.EnvironmentAttribute;
import net.minecraft.world.attribute.EnvironmentAttributes;

public class EnvironmentDefaults {
    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var lines = new ArrayList<String>();
        for (String name : List.of("fog_color", "sky_color", "fog_start_distance", "fog_end_distance",
                "water_fog_color", "water_fog_start_distance", "water_fog_end_distance",
                "ambient_light_color", "block_light_tint", "sky_light_color", "sky_light_factor")) {
            var field = EnvironmentAttributes.class.getField(name.toUpperCase(Locale.ROOT));
            var value = ((EnvironmentAttribute<?>)field.get(null)).defaultValue();
            if (value instanceof org.joml.Vector3fc rgb) {
                value = (Math.round(rgb.x() * 255) << 16) | (Math.round(rgb.y() * 255) << 8) | Math.round(rgb.z() * 255);
            } else if (!(value instanceof Number)) throw new IllegalStateException(name);
            lines.add("  \"" + name + "\": " + value);
        }
        Files.writeString(Path.of(args[0]), "{\n" + String.join(",\n", lines) + "\n}\n");
    }
}
