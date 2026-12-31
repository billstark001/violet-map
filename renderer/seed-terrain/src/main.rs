//! Process adapter for the same probe used by WebAssembly. Read the seed
//! on the first line and, for batch operations, one x,z pair per line.
use std::io::{self, BufRead};
use std::time::Instant;
use violet_seed_terrain::{Probe, predict_json};

fn main() -> Result<(), String> {
    let input = io::stdin();
    let mut lines = input.lock().lines();
    let seed = lines
        .next()
        .and_then(Result::ok)
        .and_then(|s| s.trim().parse::<i64>().ok())
        .ok_or("Expected a signed 64-bit seed on the first line")?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let int = |s: &str| s.parse::<i32>().map_err(|_| "Expected an integer");
    match args.as_slice() {
        [method, x, z, size, step] => {
            println!(
                "{}",
                predict_json(seed, int(x)?, int(z)?, int(size)?, int(step)?, method)?
            );
        }
        [mode] if mode == "evaluate" || mode == "benchmark" => {
            let mut points = Vec::new();
            for line in lines {
                let line = line.map_err(|e| e.to_string())?;
                let (x, z) = line.split_once(',').ok_or("Expected x,z")?;
                points.extend([int(x)?, int(z)?]);
            }
            let n = points.len() / 2;
            let start = Instant::now();
            let probe = Probe::new(seed, points)?;
            if mode == "benchmark" {
                eprintln!("initMs={:.3}", start.elapsed().as_secs_f64() * 1000.);
                let routes = ["macro", "slope", "density", "slopeBiome"];
                println!("route,round,ms,samples");
                for round in 0..10 {
                    for j in 0..4 {
                        let route = (round + j) % 4;
                        let start = Instant::now();
                        std::hint::black_box(probe.run(route as u32)?);
                        let ms = start.elapsed().as_secs_f64() * 1000.;
                        if round >= 3 {
                            println!("{},{round},{ms},{n}", routes[route]);
                        }
                    }
                }
            } else {
                print!("{}", probe.evaluate()?);
            }
        }
        _ => return Err("Use slope|final X Z SIZE STEP, evaluate, or benchmark".into()),
    }
    Ok(())
}
