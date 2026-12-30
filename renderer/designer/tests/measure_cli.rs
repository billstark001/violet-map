//! Read-only geometric measurements against an offline JSONL session.
mod support;
use anyhow::Result;
use serde_json::{Value, json};

#[test]
fn measure_layers_and_matching_cross_sections() -> Result<()> {
    let meta = json!({"origin":[-8,0,-8],"size":[16,16,16],
        "palette":[{"name":"minecraft:air"}],"blockEntities":[]});
    support::offline(&meta, &[0; 4 * 16 * 16 * 16], |send, _| {
        send(
            json!({"op":"brush","layer":"track","command":{"op":"fill",
            "region":{"type":"points","points":[[-3,1,-2],[2,1,-2],[-2,1,-1],[1,1,-1]]},
            "pattern":"stone"}}),
            true,
        )?;
        send(
            json!({"op":"brush","layer":"roof","command":{"op":"fill",
            "region":{"type":"points","points":[[-3,4,-2],[-3,5,-2],[-2,4,-2],[0,4,-2],[1,4,-1],[2,4,0]]},
            "pattern":"bricks"}}),
            true,
        )?;
        let saved = send(json!({"op":"inspect","at":[-3,4,-2],"save":"start"}), true)?;
        let result = send(
            json!({"op":"inspect","measure":{"axis":"x","by":"z",
            "region":{"type":"layer","name":"roof"},
            "relativeTo":{"region":{"type":"layer","name":"track"}}}}),
            true,
        )?;
        assert_eq!(result["state"], saved["state"]);
        let m = &result["result"]["measure"];
        assert_eq!(m["selected"], 6);
        assert_eq!(m["bounds"], json!([[-3, 4, -2], [2, 5, 0]]));
        assert_eq!(m["span"], 6);
        assert_eq!(m["center"], 0.);
        assert_eq!(m["offset"], 0.);
        assert_eq!(m["intervals"], json!([[-3, -2], [0, 2]]));
        assert_eq!(m["gaps"], json!([[-1, -1]]));
        assert_eq!(m["sectionCount"], 3);
        let first = &m["sections"][0];
        assert_eq!(first["coordinate"], -2);
        assert_eq!(first["selected"], 4);
        assert_eq!(first["center"], -1.);
        assert_eq!(first["reference"], 0.);
        assert_eq!(first["offset"], -1.);
        assert_eq!(m["sections"][1]["offset"], 1.5);
        assert!(m["sections"][2]["offset"].is_null());
        assert_eq!(m["truncated"], false);

        send(
            json!({"op":"brush","command":{"op":"select","name":"all",
            "from":[-4,0,-3],"to":[4,5,0]}}),
            true,
        )?;
        let row = send(
            json!({"op":"inspect","measure":{"axis":"y","by":["z","x"],
            "region":"all","mask":{"blocks":["minecraft:bri*"]},"relativeTo":5.5,"limit":2}}),
            true,
        )?;
        let m = &row["result"]["measure"];
        assert_eq!(m["sectionCount"], 5);
        assert_eq!(m["sections"].as_array().unwrap().len(), 2);
        assert_eq!(m["sections"][0]["coordinate"], json!([-2, -3]));
        assert_eq!(m["sections"][0]["center"], 5.);
        assert_eq!(m["sections"][0]["offset"], -0.5);
        assert_eq!(m["truncated"], true);

        let cut = send(
            json!({"op":"set","layer":"roof","at":{"anchor":"start"},"state":"air"}),
            true,
        )?;
        let empty = send(
            json!({"op":"inspect","measure":{"axis":"x","by":"z",
            "region":{"type":"changes"}}}),
            true,
        )?;
        assert_eq!(empty["state"], cut["state"]);
        let m = &empty["result"]["measure"];
        assert_eq!(m["selected"], 0);
        assert_eq!(m["span"], 0);
        assert_eq!(m["center"], Value::Null);
        assert_eq!(m["bounds"], Value::Null);
        assert_eq!(m["intervals"], json!([]));
        assert_eq!(m["sections"], json!([]));
        let air = send(
            json!({"op":"inspect","measure":{"axis":"x",
            "region":{"type":"changes"},"mask":{"blocks":["air"]}}}),
            true,
        )?;
        assert_eq!(air["result"]["measure"]["center"], -2.5);
        let clipped = send(
            json!({"op":"inspect","measure":{"axis":"x","limit":1,
            "from":[2,4,0],"to":{"anchor":"start"}}}),
            true,
        )?;
        assert_eq!(clipped["result"]["measure"]["intervalCount"], 2);
        assert_eq!(clipped["result"]["measure"]["intervals"], json!([[-2, -2]]));
        assert_eq!(clipped["result"]["measure"]["truncated"], true);
        assert_eq!(clipped["result"]["measure"]["max"], 2);
        Ok(())
    })
}

#[test]
fn invalid_measurements_and_masks_do_not_mutate_session() -> Result<()> {
    let meta = json!({"origin":[0,0,0],"size":[4,4,4],
        "palette":[{"name":"minecraft:stone"}],"blockEntities":[]});
    support::offline(&meta, &[0; 4 * 4 * 4 * 4], |send, initial| {
        let base = json!({"axis":"x","from":[0,0,0],"to":[3,0,0]});
        for invalid in [
            json!({"axis":"q"}),
            json!({"by":"x"}),
            json!({"by":["y","y"]}),
            json!({"by":["x","z"]}),
            json!({"limit":0}),
            json!({"limit":1025}),
            json!({"from":[-1,0,0]}),
            json!({"to":null}),
            json!({"misspelled":true}),
            json!({"region":"unknown"}),
            json!({"mask":{"block":"stone"}}),
            json!({"relativeTo":{"region":{"type":"changes"}}}),
        ] {
            let mut m = base.clone();
            m.as_object_mut()
                .unwrap()
                .extend(invalid.as_object().unwrap().clone());
            let response = send(json!({"op":"inspect","measure":m}), false)?;
            assert_eq!(response["state"], initial["state"]);
        }
        send(
            json!({"op":"inspect","measure":base,"at":[1,1,1],"save":"oops"}),
            false,
        )?;
        send(json!({"op":"inspect","at":{"anchor":"oops"}}), false)?;
        send(json!({"op":"inspect"}), false)?;
        let result = send(json!({"op":"inspect","measure":base}), true)?;
        assert_eq!(result["state"], initial["state"]);
        assert_eq!(result["result"]["measure"]["span"], 4);
        Ok(())
    })
}

#[test]
fn interval_budget_limits_details_but_preserves_full_extents() -> Result<()> {
    let x = i32::MAX - 128;
    let meta = json!({
        "origin":[x,0,0],"size":[128,65,128],"blockEntities":[],
        "palette":[{"name":"minecraft:air"},{"name":"minecraft:stone"}]
    });
    let mut cells = vec![0; 4 * 128 * 65 * 128];
    // 128 slices, each containing 64 disjoint single-cell runs.
    for block in cells[..4 * 128 * 128].as_chunks_mut::<8>().0 {
        block[0] = 1;
    }
    support::offline(&meta, &cells, |send, initial| {
        let mut query = json!({"op":"inspect","measure":{
            "axis":"x","by":"z","from":[x,0,0],"to":[x+127,64,127]
        }});
        // One more layer than the region budget allows.
        send(query.clone(), false)?;
        query["measure"]["to"][1] = json!(0);
        let response = send(query, true)?;
        assert_eq!(response["state"], initial["state"]);
        let m = &response["result"]["measure"];
        assert_eq!(m["sectionCount"], 128);
        assert_eq!(m["sections"].as_array().unwrap().len(), 64);
        assert_eq!(m["selected"], 8192);
        assert_eq!(m["intervalCount"], 64);
        assert_eq!(m["span"], 127);
        assert_eq!(m["center"], f64::from(x) + 63.5);
        assert_eq!(m["truncated"], true);
        Ok(())
    })
}
