//! Run both raster policies on the same adapter, pack, camera, and light.
use anyhow::{ensure, Context, Result};
use std::{fs, path::Path, time::Instant};
use twinview::{
    gpu::Renderer,
    orbit,
    scene::{sun, Camera, Manifest, Scene},
};

fn capture(r: &Renderer, image: &wgpu::Texture, path: &Path) -> Result<Vec<u8>> {
    let (width, height) = (image.width(), image.height());
    let row = (width * 4).div_ceil(256) * 256;
    let pixels = r.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("quality comparison readback"),
        size: u64::from(row) * u64::from(height),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut e = r.device.create_command_encoder(&Default::default());
    e.copy_texture_to_buffer(
        image.as_image_copy(),
        wgpu::ImageCopyBuffer {
            buffer: &pixels,
            layout: wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(height),
            },
        },
        image.size(),
    );
    r.queue.submit([e.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    pixels
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
    r.device.poll(wgpu::Maintain::Wait);
    rx.recv()??;
    let mapped = pixels.slice(..).get_mapped_range();
    let rgba: Vec<_> = mapped
        .chunks_exact(row as usize)
        .flat_map(|x| x[..width as usize * 4].iter().copied())
        .collect();
    let mut png = png::Encoder::new(
        std::io::BufWriter::new(fs::File::create(path)?),
        width,
        height,
    );
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    png.write_header()?.write_image_data(&rgba)?;
    Ok(rgba)
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    ensure!((3..=5).contains(&args.len()), "usage: quality_compare PACK_DIR OUT_DIR [CAMERA.json] [FIXED_STRESS_MS]; use - as the default camera");
    let (data, out) = (Path::new(&args[1]), Path::new(&args[2]));
    let replay_ms = args.get(4).map(|v| v.parse::<f64>()).transpose()?;
    ensure!(
        replay_ms.is_none_or(|x| x.is_finite() && (19. ..250.).contains(&x)),
        "invalid stress cadence"
    );
    fs::create_dir_all(out)?;
    let camera: Camera = if let Some(path) = args.get(3).filter(|x| *x != "-") {
        serde_json::from_slice(&fs::read(path)?)?
    } else {
        orbit(0., 1600, 900)
    };
    camera.check()?;
    let manifest = fs::read(data.join("manifest.json"))?;
    let manifest_len = manifest.len();
    let manifest: Manifest = serde_json::from_slice(&manifest)?;
    let mut pack = fs::File::open(data.join(&manifest.pack))?;
    ensure!(
        pack.metadata()?.len() == manifest.pack_size()?,
        "pack length mismatch"
    );
    let eager = manifest.eager.read(&mut pack)?;
    let mut scene_bytes = manifest_len as u64 + manifest.eager.length;
    let mut scene = Scene::from_manifest(manifest, &eager)?;
    let ids = scene.visible(&camera);
    if !ids.is_empty() {
        let span = &scene.manifest.palette.span;
        let palette = span.read(&mut pack)?;
        scene_bytes += span.length;
        scene.set_palette(&palette)?;
    }
    for id in ids {
        let span = &scene.manifest.chunks[id].span;
        let tile = span.read(&mut pack)?;
        scene_bytes += span.length;
        scene.add(id, &tile)?;
    }
    let backend = wgpu::util::backend_bits_from_env().unwrap_or(wgpu::Backends::PRIMARY);
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: backend,
        ..Default::default()
    });
    let (mut renderer, _) = pollster::block_on(Renderer::create(
        &instance,
        None,
        &scene,
        camera.width,
        camera.height,
    ))?;
    let output = renderer.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("full-size quality comparison"),
        size: wgpu::Extent3d {
            width: camera.width,
            height: camera.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: renderer.format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = output.create_view(&Default::default());
    let light = sun("2026-06-21T10:00:00+08:00")?;
    let mut images = vec![];
    let mut report = vec![];
    for (label, adaptive) in [("fixed", false), ("adaptive", true)] {
        for _ in 0..12 {
            renderer.draw(&view, &camera, light, 0.);
            renderer.device.poll(wgpu::Maintain::Wait);
        }
        let started = Instant::now();
        let mut frame_ms: Vec<f64> = vec![];
        let mut sizes = vec![];
        let mut draw_calls = 0;
        for i in 0..180 {
            let tick = Instant::now();
            if adaptive {
                let ms = replay_ms.map_or_else(
                    || started.elapsed().as_secs_f64() * 1000.,
                    |m| f64::from(i) * m,
                );
                renderer.observe_frame(ms);
            }
            draw_calls = renderer.draw(&view, &camera, light, 0.);
            renderer.device.poll(wgpu::Maintain::Wait);
            frame_ms.push(tick.elapsed().as_secs_f64() * 1000.);
            sizes.push(renderer.raster_size());
        }
        let mut tail = frame_ms[120..].to_vec();
        tail.sort_by(f64::total_cmp);
        report.push(serde_json::json!({
            "policy":label,"endRasterSize":renderer.raster_size(),"frameMs":frame_ms,"rasterSizes":sizes,
            "steadyP50Ms":tail[tail.len()/2],"steadyP95Ms":tail[(tail.len()*95).div_ceil(100)-1],
            "renderAttachmentsBytes":renderer.render_target_bytes(),"finalDrawCalls":draw_calls
        }));
        images.push(capture(
            &renderer,
            &output,
            &out.join(format!("{label}.png")),
        )?);
    }
    if replay_ms.is_some() {
        ensure!(
            renderer.raster_size() != (camera.width, camera.height),
            "stress cadence did not reduce raster"
        );
    }
    let mse = images[0]
        .chunks_exact(4)
        .zip(images[1].chunks_exact(4))
        .map(|(a, b)| {
            a[..3]
                .iter()
                .zip(&b[..3])
                .map(|(x, y)| ((f64::from(*x) - f64::from(*y)) / 255.).powi(2))
                .sum::<f64>()
        })
        .sum::<f64>()
        / (3. * f64::from(camera.width) * f64::from(camera.height));
    let json = serde_json::json!({
        "adapter":renderer.adapter_name,"presentationSize":[camera.width,camera.height],"camera":camera,
        "sceneBytes":scene_bytes,"staticPoseRgbNormalizedMse":mse,
        "controllerInput":replay_ms.map_or_else(||"actual serial frame-start elapsed milliseconds".to_string(),
            |x| format!("deterministic stress replay at {x} ms; not hardware timing input")),
        "frameTiming":"renderer submission + completed GPU work at a fixed camera; serial, not display cadence",
        "runs":report,
    });
    let output_json = serde_json::to_string_pretty(&json)?;
    fs::write(out.join("quality-comparison.json"), output_json).context("write quality result")?;
    Ok(())
}
