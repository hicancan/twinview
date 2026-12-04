//! Derive a reproducible eye-height diagnostic from existing pack ground.
use anyhow::{ensure, Context, Result};
use glam::Vec3;
use std::{fs, path::Path};
use twinview::scene::{Camera, Manifest, Scene};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    ensure!(
        args.len() == 5,
        "usage: ground_camera PACK EAST_M NORTH_M LOOK_EAST_M LOOK_NORTH_M"
    );
    let dir = Path::new(&args[0]);
    let geometry: Vec<f64> = args[1..]
        .iter()
        .map(|value| value.parse())
        .collect::<std::result::Result<_, _>>()?;
    let [east, north, look_east, look_north] = geometry[..] else { unreachable!() };
    ensure!(geometry.iter().all(|n| n.is_finite() && n.abs() < 1e5), "invalid local coordinates");
    ensure!((look_east - east).hypot(look_north - north) > 0.1, "look target coincides with eye");
    let manifest: Manifest = serde_json::from_slice(&fs::read(dir.join("manifest.json"))?)?;
    let size = manifest.pack_size()?;
    let mut file = fs::File::open(dir.join(&manifest.pack))?;
    ensure!(file.metadata()?.len() == size, "pack size disagrees with manifest");
    let eager = manifest.eager.read(&mut file)?;
    let scene = Scene::from_manifest(manifest, &eager)?;
    let level = scene.terrain().height([east, north]).context("no represented ground")? as f32;
    let height = level + 1.65;
    let mut camera = Camera::looking(
        Vec3::new(east as f32, north as f32, height),
        Vec3::new(look_east as f32, look_north as f32, height),
        1920,
        1080,
    );
    camera.fov_v_deg = 64.;
    camera.check()?;
    println!("{}", serde_json::to_string_pretty(&camera)?);
    eprintln!("terrain z = {level:.4} m; diagnostic eye height 1.65 m (not a traversal test)");
    Ok(())
}
