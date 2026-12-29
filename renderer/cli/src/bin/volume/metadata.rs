use super::{VERSION, input::Spec, save};
use anyhow::{Context, Result, ensure};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use std::{fs, path::Path};
use valence_nbt::{Compound, List, compound, to_binary};

fn write_file(path: &Path, root: Compound) -> Result<()> {
    let mut gz = GzEncoder::new(fs::File::create_new(path)?, Compression::default());
    to_binary(&root, &mut gz, "")?;
    gz.finish()?;
    Ok(())
}

fn dimensions(biome: &str) -> Compound {
    let overworld = compound! {
        "type" => "minecraft:overworld",
        "generator" => compound!{
            "type" => "minecraft:flat",
            "settings" => compound! {
                "biome" => biome,
                "layers" => List::Compound(vec![compound!{"height" => 1i32, "block" => "minecraft:air"}]),
                "lakes" => 0i8, "features" => 0i8, "structure_overrides" => List::End
            }
        }
    };
    let nether = compound! {
        "type" => "minecraft:the_nether",
        "generator" => compound!{
            "type" => "minecraft:noise",
            "settings" => "minecraft:nether",
            "biome_source" => compound!{"type"=>"minecraft:multi_noise", "preset"=>"minecraft:nether"}
        }
    };
    let end = compound! {
        "type" => "minecraft:the_end",
        "generator" => compound!{
            "type" => "minecraft:noise",
            "settings" => "minecraft:end",
            "biome_source" => compound!{"type"=>"minecraft:the_end"}
        }
    };
    compound! {
        "minecraft:overworld"=>overworld, "minecraft:the_nether"=>nether, "minecraft:the_end"=>end
    }
}

// Independent Java 26.4.1 world. No input save, player records or mod data.
fn documents(spec: &Spec, now: i64) -> Vec<(String, Compound)> {
    let time = spec.time.unwrap_or(5000);
    let mut docs = Vec::new();
    let mut save_data = |name: &str, state: Compound| {
        docs.push((
            format!("data/minecraft/{name}.dat"),
            compound! {"DataVersion" => VERSION, "data" => state},
        ));
    };
    save_data(
        "world_gen_settings",
        compound! {
            "seed"=>spec.seed, "bonus_chest"=>0i8, "generate_structures"=>0i8,
            "dimensions"=>dimensions(spec.biome())
        },
    );
    save_data(
        "game_rules",
        compound! {
            "minecraft:respawn_radius"=>0i32, "minecraft:spawn_mobs"=>spec.rules.spawn_mobs as i8,
            "minecraft:advance_weather"=>spec.rules.advance_weather as i8, "minecraft:advance_time"=>spec.rules.advance_time as i8,
            "minecraft:random_tick_speed"=>spec.rules.random_tick_speed, "minecraft:fire_spread_radius_around_player"=>0i32
        },
    );
    save_data(
        "world_clocks",
        compound! {
            "minecraft:overworld"=>compound!{"total_ticks"=>time},
            "minecraft:the_end"=>compound!{"total_ticks"=>time}
        },
    );
    save_data(
        "weather",
        compound! {
            "clear_weather_time"=>0i32, "rain_time"=>60000i32, "raining"=>0i8,
            "thunder_time"=>60000i32, "thundering"=>0i8
        },
    );
    let level = compound! {
        "DataVersion"=>VERSION, "version_history"=>List::Int(vec![VERSION]),
        "Version"=>compound!{"Id"=>VERSION, "Name"=>"26.4.1", "Series"=>"main", "Snapshot"=>0i8},
        "LevelName"=>spec.name.as_deref().unwrap(),
        "version"=>19133i32, "Time"=>time, "LastPlayed"=>now,
        "initialized"=>1i8, "GameType"=>spec.game_mode as i32, "allowCommands"=>spec.rules.allow_commands as i8, "WasModded"=>0i8,
        "difficulty_settings"=>compound!{"difficulty"=>spec.difficulty(), "hardcore"=>0i8, "locked"=>0i8},
        "spawn"=>compound!{
            "dimension"=>"minecraft:overworld", "pos"=>spec.spawn.to_vec(),
            "yaw"=>spec.yaw.unwrap_or(180.0), "pitch"=>spec.pitch.unwrap_or(0.0)
        },
        "DataPacks"=>compound!{
            "Enabled"=>List::String(vec!["vanilla".to_owned()]), "Disabled"=>List::End
        }
    };
    docs.push(("level.dat".to_owned(), compound! {"Data"=>level}));
    docs
}

pub fn write(spec: &Spec, root: &Path, now: i64) -> Result<()> {
    fs::create_dir_all(root.join("data/minecraft"))?;
    fs::create_dir(root.join("datapacks"))?;
    for (name, doc) in documents(spec, now) {
        write_file(&root.join(name), doc)?;
    }
    Ok(())
}

pub fn verify(spec: &Spec, root: &Path) -> Result<()> {
    for (name, expected) in documents(spec, 0) {
        let file = fs::File::open(root.join(&name)).with_context(|| format!("opening {name}"))?;
        let (mut actual, _) = save::decode(GzDecoder::new(file))?;
        if name == "level.dat" {
            let Some(valence_nbt::Value::Compound(data)) = actual.get_mut("Data") else {
                anyhow::bail!("missing level Data");
            };
            ensure!(
                matches!(data.get("LastPlayed"), Some(valence_nbt::Value::Long(t)) if *t>0),
                "invalid LastPlayed"
            );
            data.insert("LastPlayed", 0i64);
        }
        ensure!(actual == expected, "metadata mismatch in {name}");
    }
    Ok(())
}
