//! Exercise the session's camera commands without an atlas, game files or GPU.
mod support;
use anyhow::Result;
use serde_json::{Value, json};

// Compare vector components numerically, including the sign variants of zero.
fn xyz(value: &Value) -> [f64; 3] {
    std::array::from_fn(|i| value[i].as_f64().unwrap())
}

#[test]
fn batch_preview_rejects_the_whole_request_before_drawing() -> Result<()> {
    let meta = json!({
        "origin":[0,0,0], "size":[16,16,16],
        "palette":[{"name":"minecraft:air"}], "blockEntities":[],
        "camera":{"eye":[0,5,8],"target":[0,5,0]}
    });
    // No atlas here: accidentally drawing the first item instead of planning
    // the second would produce an unrelated resource error.
    support::offline(&meta, &[0; 4 * 16 * 16 * 16], |send, initial| {
        send(
            json!({"op":"camera","move":{"right":2},"save":"front"}),
            true,
        )?;
        let before = send(json!({"op":"status"}), true)?;
        let tmp = std::env::temp_dir();
        let first_name = format!("violet-preview-{}-first.png", std::process::id());
        let first = json!({"view":{"from":"front","move":{"forward":1}},
            "path":tmp.join(&first_name)});
        let second = tmp.join(format!("violet-preview-{}-second.png", std::process::id()));
        for (bad, message) in [
            (json!({"path":tmp.join(".").join(&first_name)}), "duplicate"),
            (json!({"path":""}), "filename"),
            (json!({"path":"not-a-file/"}), "filename"),
            (json!({"path":second,"view":{"from":"missing"}}), "bookmark"),
            (json!({"path":second,"hide":"missing"}), "selection"),
            (
                json!({"path":second,"overlay":{"diff":true}}),
                "requires compare",
            ),
            (json!({"path":second,"compare":true}), "no previous change"),
            (json!({"path":std::env::current_exe()?}), "non-PNG"),
        ] {
            let reply = send(json!({"op":"preview","views":[first,bad]}), false)?;
            let error = reply["error"].as_str().unwrap();
            assert!(
                error.contains("views[1]") && error.contains(message),
                "{error}"
            );
            assert_eq!(reply["state"], initial["state"]);
        }
        for bad in [
            json!({"op":"preview","views":[]}),
            json!({"op":"preview","views":vec![first.clone(); 17]}),
            json!({"op":"preview","views":[{"view":{}}]}),
            json!({"op":"preview","views":[{"path":second,"unknown":true}]}),
            json!({"op":"preview","views":[first],"view":{}}),
            json!({"op":"preview","views":[first],"path":second}),
            json!({"op":"preview","views":[first],"frame":{"encode":false}}),
            json!({"op":"preview","views":[first],"frame":{"camera":meta["camera"]}}),
        ] {
            send(bad, false)?;
        }
        assert_eq!(
            send(json!({"op":"status"}), true)?["result"],
            before["result"]
        );
        Ok(())
    })
}

#[test]
fn session_camera_bookmarks_and_focus_without_gpu() -> Result<()> {
    let meta = json!({
        "origin":[-8,64,-8], "size":[16,16,16],
        "palette":[{"name":"minecraft:air"}],
        "blockEntities":[],
        "camera":{"eye":[-1.5,68.5,14.5],"target":[-1.5,68.5,0.5],"fov":65}
    });
    support::offline(&meta, &[0; 4 * 16 * 16 * 16], |send, initial| {
        let base = send(json!({"op":"camera","save":"base"}), true)?;
        assert_eq!(base["state"], initial["state"]);
        assert_eq!(base["result"]["camera"]["eye"], meta["camera"]["eye"]);
        assert_eq!(base["result"]["camera"]["target"], meta["camera"]["target"]);
        assert_eq!(xyz(&base["result"]["camera"]["up"]), [0., 1., 0.]);
        assert_eq!(xyz(&base["result"]["basis"]["forward"]), [0., 0., -1.]);
        for normal in [
            [1, 0, 0],
            [-1, 0, 0],
            [0, 1, 0],
            [0, -1, 0],
            [0, 0, 1],
            [0, 0, -1],
        ] {
            let saved = send(
                json!({"op":"inspect","at":[0,68,0],"save":"face","normal":normal}),
                true,
            )?;
            let facing = send(
                json!({"op":"camera","focus":{"from":{"anchor":"face"},
            "direction":{"anchor":"face","as":"direction"}}}),
                true,
            )?;
            for axis in ["right", "up"] {
                assert_eq!(
                    xyz(&saved["result"]["anchor"][axis]),
                    xyz(&facing["result"]["basis"][axis])
                );
            }
        }
        send(json!({"op":"camera","from":"base"}), true)?;
        send(json!({"op":"preview","frame":{"angle":0.6}}), false)?;
        let step = send(
            json!({"op":"camera","move":{"forward":2,"up":1,"right":3},"turn":{"yaw":90}}),
            true,
        )?;
        assert_eq!(step["result"]["camera"]["eye"], json!([1.5, 69.5, 12.5]));
        assert_eq!(xyz(&step["result"]["basis"]["forward"]), [1., 0., 0.]);
        let top = send(
            json!({"op":"camera","set":{"eye":[0,75,0],"target":[0,65,0],"orthoHeight":12}}),
            true,
        )?;
        assert_eq!(xyz(&top["result"]["camera"]["up"]), [0., 0., -1.]);
        assert_eq!(top["result"]["camera"]["orthoHeight"], json!(12.));
        // Reject invalid poses before changing either the camera or the bookmark.
        for request in [
            json!({"op":"camera","from":"missing"}),
            json!({"op":"camera","from":"base","fov":0,"save":"base"}),
            json!({"op":"camera","set":{"eye":[0,0,0],"target":[0,0,0]}}),
            json!({"op":"camera","focus":{"region":{"type":"changes"}}}),
        ] {
            send(request, false)?;
            let current = send(json!({"op":"camera"}), true)?;
            assert_eq!(current["result"]["camera"], top["result"]["camera"]);
        }
        let restored = send(json!({"op":"camera","from":"base"}), true)?;
        assert_eq!(restored["result"]["camera"], base["result"]["camera"]);
        assert_eq!(restored["state"], initial["state"]);

        let wall = send(
            json!({"op":"brush","layer":"wall","command":{
                "op":"fill","from":[-4,65,-2],"to":[0,67,-2],"pattern":"stone"
            }}),
            true,
        )?;
        let face = send(
            json!({"op":"camera","focus":{"region":{"type":"layer","name":"wall"},"direction":"north"}}),
            true,
        )?;
        assert_eq!(
            face["result"]["camera"]["target"],
            json!([-1.5, 66.5, -1.5])
        );
        assert_eq!(xyz(&face["result"]["basis"]["forward"]), [0., 0., 1.]);
        assert_eq!(face["state"], wall["state"]);
        send(
            json!({"op":"brush","command":{
                "op":"select","name":"lintel","from":[-4,67,-2],"to":[0,67,-2]
            }}),
            true,
        )?;
        let lintel = send(json!({"op":"camera","focus":{"region":"lintel"}}), true)?;
        assert_eq!(
            lintel["result"]["camera"]["target"],
            json!([-1.5, 67.5, -1.5])
        );
        assert_eq!(lintel["state"], wall["state"]);

        // Only the most recent change contributes, even when it removed a block.
        let cut = send(
            json!({"op":"set","layer":"wall","at":[-3,66,-2],"state":"air"}),
            true,
        )?;
        let changes = send(
            json!({"op":"camera","focus":{"region":{"type":"changes"}}}),
            true,
        )?;
        assert_eq!(
            changes["result"]["camera"]["target"],
            json!([-2.5, 66.5, -1.5])
        );
        assert_eq!(changes["state"], cut["state"]);
        assert_eq!(send(json!({"op":"undo"}), true)?["state"], wall["state"]);
        assert_eq!(
            send(json!({"op":"camera","from":"base"}), true)?["result"]["camera"],
            base["result"]["camera"]
        );
        assert_eq!(send(json!({"op":"redo"}), true)?["state"], cut["state"]);

        Ok(())
    })
}
