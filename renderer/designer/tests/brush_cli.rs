//! Drive the public JSONL endpoint against a tiny in-memory-equivalent scene.
//! No game files, Java installation, GPU, or pre-generated fixture required.
mod support;
use anyhow::Result;
use serde_json::json;

#[test]
fn named_selection_cloning_and_rollback_over_jsonl() -> Result<()> {
    let meta = json!({
        "origin":[-8,64,-8], "size":[16,16,16],
        "palette":[{"name":"minecraft:air"}, {"name":"minecraft:chest"}],
        "blockEntities":[{"position":[2,64,0]}]
    });
    let mut cells = vec![0; 4 * 16 * 16 * 16];
    cells[4 * (10 + 16 * 8)] = 1;
    support::offline(&meta, &cells, |send, initial| {
        // Statistics and named tools must not implicitly create layers or revisions.
        let count = send(
            json!({"op":"brush","layer":"phantom","command":{
                "op":"count","from":[0,64,0],"to":[3,64,0],"mask":{"protected":false}
            }}),
            true,
        )?;
        assert_eq!(count["result"]["brush"]["selected"], 3);
        assert_eq!(count["state"], initial["state"]);

        send(json!({"op":"begin"}), true)?;
        let source = send(
            json!({"op":"brush","layer":"rails","group":"port/bridge","command":{
                "op":"line","from":[0,65,0],"to":[2,65,0],"pattern":"oak_stairs[facing=north]"
            }}),
            true,
        )?;
        assert_eq!(source["state"]["changes"], 3);
        assert_eq!(source["state"]["groups"], 2);
        let route = json!({"op":"validate","query":{"op":"batch","queries":{
            "route":{"op":"walk","points":[[0,66,0],[2,66,0]]},
            "width":{"op":"corridor","points":[[0,66,0],[2,66,0]],"height":2,"tolerance":0.65},
            "placements":{"op":"check"}
        }}});
        let checked = send(route.clone(), true)?;
        assert_eq!(checked["state"], source["state"]);
        assert_eq!(checked["result"]["route"]["reachable"], true);
        assert_eq!(checked["result"]["width"]["failures"], 0);
        assert_eq!(checked["result"]["placements"]["changed"], 3);
        let bad = send(
            json!({"op":"validate","query":{"op":"walk","points":[]}}),
            false,
        )?;
        assert_eq!(bad["state"], source["state"]);
        let selection = send(
            json!({"op":"brush","command":{
                "op":"select","name":"run","region":{"type":"group","name":"port"},
                "mask":{"properties":{"facing":"north"}}
            }}),
            true,
        )?;
        assert_eq!(selection["result"]["brush"]["selected"], 3);
        let copy = send(
            json!({"op":"brush","command":{"op":"copy","region":"run"}}),
            true,
        )?;
        assert_eq!(copy["state"], source["state"]);
        let edited = send(
            json!({"op":"brush","layer":"rails","command":{
                "op":"clone","to":[-2,65,0],"step":[-2,0,0],"count":2,"rotate":90
            }}),
            true,
        )?;
        assert_eq!(edited["state"]["changes"], 9);
        let probe = send(json!({"op":"inspect","at":[-4,65,2]}), true)?;
        assert!(
            probe["result"]["composed"]
                .as_str()
                .unwrap()
                .contains("facing=east")
        );
        let committed = send(json!({"op":"commit","title":"bridge"}), true)?;
        assert_eq!(committed["state"]["revision"], 1);

        // A failed command keeps the previous draft intact. Rollback also restores
        // the clipboard and named selection as they were at the transaction boundary.
        send(json!({"op":"begin"}), true)?;
        let cleared = send(
            json!({"op":"brush","layer":"rails","command":{
                "op":"clear","region":"run"
            }}),
            true,
        )?;
        assert_eq!(cleared["state"]["changes"], 6);
        send(
            json!({"op":"brush","command":{
                "op":"select","name":"run","from":[0,65,0],"to":[0,65,0]
            }}),
            true,
        )?;
        send(
            json!({"op":"brush","command":{"op":"copy","region":"run"}}),
            true,
        )?;
        let rejected = send(
            json!({"op":"brush","layer":"unsafe","command":{
                "op":"fill","from":[0,64,0],"to":[2,64,0],"pattern":"stone"
            }}),
            false,
        )?;
        assert!(rejected["error"].as_str().unwrap().contains("protected"));
        assert_eq!(rejected["state"], cleared["state"]);
        let reverted = send(json!({"op":"rollback"}), true)?;
        assert_eq!(reverted["state"], committed["state"]);
        let restored = send(
            json!({"op":"brush","command":{"op":"count","region":"run"}}),
            true,
        )?;
        assert_eq!(restored["result"]["brush"]["selected"], 3);
        let pasted = send(
            json!({"op":"brush","layer":"rails","command":{
                "op":"paste","to":[0,66,0]
            }}),
            true,
        )?;
        assert_eq!(pasted["state"]["changes"], 12);
        let undo = send(json!({"op":"undo"}), true)?;
        assert_eq!(undo["state"], committed["state"]);
        let redo = send(json!({"op":"redo"}), true)?;
        assert_eq!(redo["state"], pasted["state"]);

        Ok(())
    })
}
