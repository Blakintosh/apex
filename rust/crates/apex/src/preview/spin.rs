//! `APEX_PREVIEW_SPIN=<frames>` (C# `ToolsGfxPreviewViewport` spin, AP-PREV-48, -71): 3 s after a preview's first model
//! is drawn, the camera orbits 360° over N frames, one step per frame drawn, and the cpu, gpu and frame-to-frame times
//! are logged (avg / median / p95 ms, and fps) to `APEX_PREVIEW_STATS_LOG`. A scripted measurement: inert otherwise.

use std::time::Duration;

use titanium::prelude::*;

use super::pane::Pane;

/// The frames to spin over, when set.
pub fn frames() -> Option<u32> {
    std::env::var("APEX_PREVIEW_SPIN").ok()?.trim().parse::<u32>().ok().filter(|n| *n > 0)
}

/// "avg a / median m / p95 p ms", or "n/a".
pub fn summary(values: &[f64]) -> String {
    if values.is_empty() {
        return "n/a".into();
    }
    let mut o = values.to_vec();
    o.sort_by(f64::total_cmp);
    let avg = values.iter().sum::<f64>() / values.len() as f64;
    let p95 = o[((o.len() as f64 * 0.95) as usize).min(o.len() - 1)];
    format!("avg {avg:.2} / median {:.2} / p95 {p95:.2} ms", o[o.len() / 2])
}

/// The log line (the first frame-to-frame time is the wait before the spin, so it is left out).
pub fn line(name: &str, width: u32, height: u32, cpu: &[f64], gpu: &[f64], wall: &[f64]) -> String {
    let wall = wall.get(1..).unwrap_or_default();
    let fps = if wall.is_empty() { 0.0 } else { 1000.0 / (wall.iter().sum::<f64>() / wall.len() as f64) };
    format!(
        "{name} | SPIN {} frames at {width}x{height}: cpu {}; gpu {}; frame-to-frame {} ({fps:.0} fps)",
        cpu.len(),
        summary(cpu),
        summary(gpu),
        summary(wall)
    )
}

impl Pane {
    /// Starts the spin once, when the variable asks for one.
    pub(super) fn start_spin(&mut self, cx: &mut Context<Self>) {
        let Some(total) = frames() else { return };
        if self.spin_started {
            return;
        }
        let Some(stats) = self.view.as_ref().map(|v| v.stats.clone()) else { return };
        self.spin_started = true;
        let name = self.name.to_string();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let read = || stats.lock().map(|s| s.clone()).unwrap_or_default();
            let step = 360.0 / total as f32;
            let turn = |cx: &mut titanium::actions::gpui::AsyncApp| {
                this.update(cx, |p, cx| {
                    p.camera.yaw += step;
                    p.push_camera(cx);
                })
            };
            let (mut cpu, mut gpu, mut wall) = (Vec::new(), Vec::new(), Vec::new());
            let mut seen = read().frames;
            let mut last_gpu = f64::NAN;
            let mut clock = crate::clock::now().0;
            let mut left = total;
            let started = crate::clock::now().0;
            if turn(cx).is_err() {
                return;
            }
            while left > 0 && crate::clock::now().0.saturating_sub(started) < 120_000 {
                cx.background_executor().timer(Duration::from_millis(2)).await;
                let s = read();
                if !s.gpu_ms.is_nan() && s.gpu_ms != last_gpu {
                    last_gpu = s.gpu_ms;
                    gpu.push(s.gpu_ms);
                }
                if s.frames == seen {
                    continue;
                }
                seen = s.frames;
                cpu.push(s.cpu_ms);
                let now = crate::clock::now().0;
                wall.push(now.saturating_sub(clock) as f64);
                clock = now;
                left -= 1;
                if left > 0 && turn(cx).is_err() {
                    return;
                }
            }
            let s = read();
            ap_render::preview::stats_log::append(&line(&name, s.width, s.height, &cpu, &gpu, &wall));
        })
        .detach(); // detach: a scripted measurement that ends by itself
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_prev_48_the_spin_line_reads_like_the_c_sharp() {
        assert_eq!(summary(&[]), "n/a");
        assert_eq!(summary(&[1.0, 2.0, 3.0, 4.0]), "avg 2.50 / median 3.00 / p95 4.00 ms");
        let l = line("gun", 800, 450, &[1.0], &[2.0], &[500.0, 10.0, 10.0]);
        assert_eq!(l, "gun | SPIN 1 frames at 800x450: cpu avg 1.00 / median 1.00 / p95 1.00 ms; gpu avg 2.00 / median 2.00 / p95 2.00 ms; frame-to-frame avg 10.00 / median 10.00 / p95 10.00 ms (100 fps)");
    }
}
