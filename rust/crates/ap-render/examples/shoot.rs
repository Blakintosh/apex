//! Renders a model from the install offscreen to a PNG: `cargo run -p ap-render --example shoot -- <xmodel> <out.png>
//! [size]`. Reads APEX_BO3_ROOT (default: the Steam path); Apex's cache goes to a temp folder. With
//! `APEX_SHOOT_PROVISIONAL` set, images that need converting are shown uncompressed (`DataOptions::provisional_images`).

// allow: a command-line tool reports on stderr.
#![allow(clippy::print_stderr)]

use std::sync::Arc;

use anyhow::{Context as _, Result};
use ap_render::assets::{ModelOptions, prepare_model};
use ap_render::data::{DataOptions, RenderData};
use ap_render::environment::Environment;
use ap_render::shooter::Shooter;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let name = args.get(1).context("usage: shoot <xmodel> <out.png> [size]")?;
    let out = args.get(2).context("usage: shoot <xmodel> <out.png> [size]")?;
    let size: u32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(768);
    let root = std::env::var("APEX_BO3_ROOT").unwrap_or_else(|_| r"I:\SteamLibrary\steamapps\common\Call of Duty Black Ops III".into());
    let cache = std::env::temp_dir().join("ap-render-shoot-cache");
    let t = std::time::Instant::now();
    let data = Arc::new(RenderData::open(std::path::Path::new(&root), DataOptions { apex_cache_root: Some(cache), provisional_images: std::env::var_os("APEX_SHOOT_PROVISIONAL").is_some(), ..DataOptions::default() })?);
    let env = Arc::new(Environment::load(data.clone())?);
    let model = Arc::new(prepare_model(&data, name, &ModelOptions { skip_broken_materials: true, ..ModelOptions::default() })?);
    for w in &model.warnings {
        eprintln!("warn  {w}");
    }
    let prepared_ms = t.elapsed().as_millis();
    let mut shooter = Shooter::new(env)?;
    let camera = Shooter::three_quarter(&model);
    let img = shooter.shoot(Some(model), camera, size)?;
    img.save_png(std::path::Path::new(out))?;
    let stats = shooter.renderer.stats.lock().map(|s| s.clone()).unwrap_or_default();
    eprintln!("{name}: prepared in {prepared_ms} ms, {} tris LOD{} on {}, model error {:?}, sky {}", stats.triangles, stats.lod, stats.adapter, stats.model_error, stats.sky_ready);
    Ok(())
}
