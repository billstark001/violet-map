//! A camera, two stone blocks and a protected chest. Deliberately omit the
//! atlas and render resources to exercise the offline designer protocol.
mod support;
use anyhow::Result;
use serde_json::json;

#[test]
fn offline_probe_anchors_and_draft_edits() -> Result<()> {
    let meta = json!({
        "origin":[-16,64,0], "size":[16,16,16],
        "palette":[{"name":"minecraft:air"},{"name":"minecraft:stone"},{"name":"minecraft:chest"}],
        "blockEntities":[{"position":[-5,68,6]}],
        "camera":{"eye":[-8.5,68.5,14.5],"target":[-8.5,68.5,6.5],"fov":60}
    });
    let mut cells = vec![0; 4 * 16 * 16 * 16];
    for (x, id) in [(7, 1), (8, 1), (11, 2)] {
        cells[4 * (x + 16 * (6 + 16 * 4))] = id;
    }
    support::offline(&meta, &cells, |send, initial| {
        send(
            json!({"op":"validate","query":{"op":"batch","queries":{"anchor":{"op":"check"}}}}),
            true,
        )?;
        // Point at a negative X cell. The near face is 7.5 blocks away, while
        // the center of that block (the camera target) is 8 blocks away.
        let voxel = json!({"op":"probe","view":{},"mode":"voxel","pixels":[[479.5,359.5]]});
        let mut save = voxel.clone();
        save["save"] = json!("A");
        let reply = send(save, true)?;
        assert_eq!(reply["state"], initial["state"]);
        let hit = &reply["result"]["pixels"][0];
        assert_eq!(hit["hit"], true);
        assert_eq!(hit["at"], json!([-9, 68, 6]));
        assert_eq!(hit["point"], json!([-8.5, 68.5, 7.0]));
        assert_eq!(hit["distance"], 7.5);
        assert_eq!(hit["normal"], json!([0., 0., 1.]));
        assert_eq!(hit["adjacent"], json!([-9, 68, 7]));
        assert_eq!(hit["adjacentState"], "air");
        assert_eq!(reply["result"]["anchor"]["direction"], "south");
        let project = json!({"op":"probe","mode":"voxel","view":{},
            "blocks":[{"anchor":"A"}],"points":[{"anchor":"A","as":"center"}]
        });
        let projected = send(project.clone(), true)?;
        let block = &projected["result"]["blocks"][0];
        assert_eq!(block["pixel"], json!([479.5, 359.5]));
        assert_eq!(block["occluded"], false);
        assert!(block["coverage"]["visible"].as_u64().unwrap() > 0);
        assert_eq!(projected["result"]["points"][0]["pixel"], block["pixel"]);

        // A construction plane does not require a solid block or change the
        // active camera. Its location may lie inside an empty cell.
        let plane = send(
            json!({"op":"probe","mode":"plane","pixels":[[479.5,359.5]],
                "view":{"set":{"eye":[-8.5,78.5,6.5],"target":[-8.5,68.5,6.5],"orthoHeight":12}},
                "plane":{"point":[0,72.25,0],"normal":[0,1,0]}
            }),
            true,
        )?;
        let hit = &plane["result"]["pixels"][0];
        assert_eq!(hit["hit"], true);
        assert_eq!(hit["point"], json!([-8.5, 72.25, 6.5]));
        assert_eq!(hit["distance"], 6.25);
        assert_eq!(hit["at"], json!([-9, 72, 6]));
        let parallel = send(
            json!({"op":"probe","mode":"plane","view":{},"pixels":[[479.5,359.5]],
                "plane":{"point":[0,72,0],"normal":[0,1,0]}
            }),
            true,
        )?;
        assert_eq!(parallel["result"]["pixels"][0]["hit"], false);
        send(
            json!({"op":"probe","mode":"voxel","view":{},"pixels":[[960,0]],"save":"A"}),
            false,
        )?;
        let moved = send(
            json!({"op":"camera","from":"scene","move":{"forward":2},"save":"near"}),
            true,
        )?;
        assert_eq!(moved["result"]["camera"]["eye"], json!([-8.5, 68.5, 12.5]));
        let close = send(voxel.clone(), true)?;
        assert_eq!(close["result"]["pixels"][0]["distance"], 5.5);
        send(json!({"op":"camera","from":"scene"}), true)?;

        let inspected = send(
            json!({"op":"inspect","at":{"anchor":"A"},"to":[-6,72,6],
                "save":"roof","normal":[0,1,0],"scan":[1,0,0],
                "slice":{"axis":"z","radius":[1,1],"depth":2}
            }),
            true,
        )?;
        let info = &inspected["result"];
        assert_eq!(info["composed"], "stone");
        assert_eq!(info["protected"], false);
        assert_eq!(info["anchor"]["up"], json!([0, 0, -1]));
        assert_eq!(info["measure"]["delta"], json!([3, 4, 0]));
        assert_eq!(info["measure"]["distance"], 5.);
        assert_eq!(info["measure"]["span"], json!([4, 5, 1]));
        assert_eq!(info["scan"]["sameIncludingStart"], 2);
        let slice = &info["slice"];
        assert_eq!(slice["origin"], json!([-10, 69, 6]));
        assert_eq!(slice["rowStep"], json!([0, -1, 0]));
        assert_eq!(slice["palette"], json!(["air", "stone"]));
        assert_eq!(slice["planes"][0]["ids"][1], json!([0, 1, 1]));
        assert_eq!(slice["planes"][1]["ids"][1], json!([0, 0, 0]));
        let gap = send(
            json!({"op":"inspect","at":[-9,68,10],"scan":[0,0,-1]}),
            true,
        )?;
        assert_eq!(gap["result"]["scan"]["obstacle"]["gap"], 3);
        let chest = send(
            json!({"op":"inspect","at":{"anchor":"A","offset":[4,0,0]}}),
            true,
        )?;
        assert_eq!(chest["result"]["protected"], true);
        assert_eq!(chest["state"], initial["state"]);

        // The first anchor is relative to the visible south face. The second
        // uses the top face, so local up moves north and local out moves up.
        send(json!({"op":"begin"}), true)?;
        let line = send(
            json!({"op":"brush","layer":"trim","command":{"op":"line",
                "from":{"anchor":"A","local":[-1,0,1]},"to":{"anchor":"A","local":[1,0,1]},
                "pattern":"bricks"
            }}),
            true,
        )?;
        assert_eq!(line["state"]["changes"], 3);
        let now = send(voxel.clone(), true)?;
        assert_eq!(now["result"]["pixels"][0]["at"], json!([-9, 68, 7]));
        let blocked = send(project, true)?;
        let block = &blocked["result"]["blocks"][0];
        assert_eq!(block["occluded"], true);
        assert_eq!(block["first"]["at"], json!([-9, 68, 7]));
        assert_eq!(block["coverage"]["visible"], 0);
        let trim = send(
            json!({"op":"inspect","at":{"anchor":"A","local":[0,0,1]},"save":"draft"}),
            true,
        )?;
        assert_eq!(trim["result"]["original"], "air");
        assert_eq!(trim["result"]["composed"], "bricks");
        assert_eq!(trim["result"]["layer"], "trim");
        let edit = send(
            json!({"op":"set","layer":"trim","state":"stone",
                "at":{"anchor":"roof","local":[1,1,1],"offset":[0,0,1]}
            }),
            true,
        )?;
        assert_eq!(edit["state"]["revision"], 0);
        let previous = send(json!({"op":"diff","limit":1}), true)?;
        assert_eq!(previous["result"]["changed"], 1);
        assert_eq!(
            previous["result"]["samples"][0],
            json!({"at":[-8,69,6],"before":"air","after":"stone"})
        );
        let whole = send(json!({"op":"diff","revision":0,"limit":2}), true)?;
        assert_eq!(whole["result"]["changed"], 4);
        assert_eq!(
            whole["result"]["bounds"],
            json!([[-10, 68, 6], [-8, 69, 7]])
        );
        assert_eq!(whole["result"]["samples"].as_array().unwrap().len(), 2);
        let rejected = send(
            json!({"op":"set","layer":"trim","at":{"anchor":"A","offset":[4,0,0]},"state":"air"}),
            false,
        )?;
        assert!(rejected["error"].as_str().unwrap().contains("protected"));
        assert_eq!(rejected["state"], edit["state"]);

        // Rollback restores the previous meaning of a reused name and discards
        // anchors that were first introduced inside the transaction.
        send(json!({"op":"inspect","at":[-8,68,6],"save":"A"}), true)?;
        let reverted = send(json!({"op":"rollback"}), true)?;
        assert_eq!(reverted["state"], initial["state"]);
        send(json!({"op":"inspect","at":{"anchor":"draft"}}), false)?;
        let restored = send(json!({"op":"inspect","at":{"anchor":"A"}}), true)?;
        assert_eq!(restored["result"]["at"], json!([-9, 68, 6]));
        let final_view = send(voxel, true)?;
        assert_eq!(final_view["result"]["pixels"][0]["at"], json!([-9, 68, 6]));
        Ok(())
    })
}
