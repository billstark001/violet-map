use super::*;

fn pixel(img: &Image, x: u32, y: u32) -> &[u8] {
    let index = ((x + y * img.width) * 4) as usize;
    &img.rgba[index..index + 4]
}

fn source_index(x: u32, y: u32) -> usize {
    ((x + y * WIDTH) * 4) as usize
}

#[test]
fn unchanged_source_and_edge_crop() -> Result<()> {
    let mut rgba = vec![15; PIXELS * 4];
    let i = source_index(WIDTH - 1, 0);
    rgba[i..i + 4].copy_from_slice(&[11, 22, 33, 44]);
    let plain = draw(&rgba, None, &Options::default(), &[], &[])?;
    assert_eq!(plain.rgba, rgba);
    let options: Options = serde_json::from_value(json!({
        "center":[WIDTH-1,0],"radius":1,"zoom":3
    }))?;
    let crop = draw(&rgba, None, &options, &[], &[])?;
    assert_eq!((crop.width, crop.height), (6, 6));
    assert_eq!(crop.meta["rect"], json!([WIDTH - 2, 0, 2, 2]));
    assert_eq!(pixel(&crop, 5, 2), [11, 22, 33, 44]);
    assert_eq!(pixel(&crop, 2, 2), [15; 4]);
    assert_eq!(pixel(&crop, 5, 3), [15; 4]);
    let data = output(crop, None)?;
    assert!(data["image"].is_null());
    assert!(
        data["output"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,iVBOR")
    );
    Ok(())
}

#[test]
fn before_left_diff_on_right_with_original_coordinates() -> Result<()> {
    let old = vec![20; PIXELS * 4];
    let mut rgba = old.clone();
    rgba[source_index(0, 0)] += 10; // outside crop
    rgba[source_index(12, 11) + 1] += 2; // equal to threshold
    rgba[source_index(12, 12) + 3] += 40; // alpha only
    rgba[source_index(11, 12) + 2] += 3;
    let options: Options = serde_json::from_value(json!({
        "center":[12,12],"radius":2,"zoom":4,"diff":true
    }))?;
    let img = draw(&rgba, Some(&old), &options, &[], &[])?;
    assert_eq!((img.width, img.height), (40, 20));
    assert_eq!(img.meta["panels"][1]["offset"], json!([20, 0]));
    assert_eq!(img.meta["diff"]["changedPixels"], 1);
    assert_eq!(img.meta["diff"]["bounds"], json!([[11, 12], [11, 12]]));
    assert_eq!(pixel(&img, 4, 8), [20; 4]);
    assert_eq!(&pixel(&img, 24, 8)[..3], ink::DIFF);
    assert_eq!(pixel(&img, 28, 4), [20, 22, 20, 20]);
    let same = draw(&old, Some(&old), &options, &[], &[])?;
    assert_eq!(same.meta["diff"]["changedPixels"], 0);
    assert!(same.meta["diff"]["bounds"].is_null());
    Ok(())
}

#[test]
fn cropped_mask_matches_full_frame_and_keeps_holes() -> Result<()> {
    let rgba = vec![80; PIXELS * 4];
    let options: Options = serde_json::from_value(json!({
        "center":[10,20],"radius":2,"zoom":24
    }))?;
    let mut local = vec![2; 25];
    local[12] = 0; // the centroid has no visible surface
    let mut full = vec![0; PIXELS];
    for (i, &v) in local.iter().enumerate() {
        full[(18 + i / 5) * WIDTH as usize + 8 + i % 5] = v;
    }
    let img = draw(&rgba, None, &options, &local, &[])?;
    let other = draw(&rgba, None, &options, &full, &[])?;
    assert_eq!(img.rgba, other.rgba);
    assert_eq!(img.meta, other.meta);
    let label = &img.meta["markers"][0];
    assert_eq!(label["pixels"], 24);
    assert_eq!(label["pixel"], json!([10, 19]));
    assert_eq!(label["anchor"], json!([60, 36]));
    assert!(!label["label"].is_null());
    assert_eq!(&pixel(&img, 60, 47)[..3], color(2));
    assert_eq!(pixel(&img, 60, 60), [80; 4]);
    Ok(())
}

#[test]
fn grid_markers_and_reticle_never_cross_panel_edges() -> Result<()> {
    let rgba = vec![90; PIXELS * 4];
    let options: Options = serde_json::from_value(json!({
        "center":[0,0],"radius":32,"zoom":4,"grid":8,"crosshair":true
    }))?;
    let plain = draw(&rgba, Some(&rgba), &options, &[], &[])?;
    let img = draw(
        &rgba,
        Some(&rgba),
        &options,
        &[],
        &[(9, [0, 0]), (5, [40, 0])],
    )?;
    assert_eq!(img.meta["markers"].as_array().unwrap().len(), 1);
    assert_eq!(img.meta["markers"][0]["anchor"], json!([134, 2]));
    assert_ne!(img.rgba, plain.rgba);
    for y in 0..132 {
        for x in 0..132 {
            assert_eq!(pixel(&img, x, y), pixel(&plain, x, y));
        }
    }
    assert_eq!(&pixel(&img, 2, 10)[..3], [255; 3]);
    assert_eq!(&pixel(&img, 34, 50)[..3], [255; 3]);
    Ok(())
}

#[test]
fn reject_bad_input_before_allocating_output() -> Result<()> {
    let rgba = vec![90; PIXELS * 4];
    for bad in [
        json!({"center":[WIDTH,0]}),
        json!({"zoom":0}),
        json!({"grid":0}),
        json!({"zoom":32}),
        json!({"diff":true}),
    ] {
        let options = serde_json::from_value(bad)?;
        assert!(draw(&rgba, None, &options, &[], &[]).is_err());
    }
    assert!(serde_json::from_value::<Options>(json!({"centre":[1,2]})).is_err());
    let options = Options::default();
    assert!(draw(&[], None, &options, &[], &[]).is_err());
    assert!(draw(&rgba, Some(&[]), &options, &[], &[]).is_err());
    assert!(draw(&rgba, None, &options, &[1], &[]).is_err());
    assert!(draw(&rgba, None, &options, &[], &[(1, [0, HEIGHT])]).is_err());
    Ok(())
}
