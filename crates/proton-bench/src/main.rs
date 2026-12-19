//! Analyze externally captured frame times, without fabricating benchmark data.
use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs;

const MATCH_KEYS: &[&str] = &["device", "driver", "minecraft", "world", "camera_path", "resolution", "render_distance", "quality", "capture_method", "thermal_state"];

#[derive(Debug)]
struct Run { metadata: BTreeMap<String, String>, frames_ms: Vec<f64>, peak_vram_bytes: Option<u64>, cold_start_ms: Option<f64> }
fn positive_number(value: &str, label: &str) -> Result<f64, String> {
    let n = value.parse::<f64>().map_err(|_| format!("invalid {label}"))?;
    if !n.is_finite() || n <= 0. || n > 1_000_000_000. { return Err(format!("{label} must be finite, positive, and at most 1,000,000,000 ms")); }
    Ok(n)
}
fn parse(content: &str) -> Result<Run, String> {
    let mut metadata = BTreeMap::new();
    let mut frames_ms = Vec::new();
    let mut header = false;
    for (i, line) in content.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() { continue; }
        if let Some(comment) = line.strip_prefix('#') {
            if header { return Err(format!("metadata after data header on line {}", i + 1)); }
            let (key,value) = comment.trim().split_once('=').ok_or_else(|| format!("invalid metadata on line {}", i+1))?;
            let key = key.trim(); let value = value.trim();
            if key.is_empty() || value.is_empty() || metadata.insert(key.to_owned(), value.to_owned()).is_some() { return Err(format!("empty or duplicate metadata on line {}", i+1)); }
        } else if !header {
            if line != "frame_ms" { return Err("expected frame_ms header".into()); }
            header = true;
        } else {
            frames_ms.push(positive_number(line, "frame time")?);
        }
    }
    if !header || frames_ms.is_empty() { return Err("missing frame samples".into()); }
    for key in MATCH_KEYS.iter().copied().chain(["renderer", "renderer_revision"]) {
        if !metadata.contains_key(key) { return Err(format!("missing metadata: {key}")); }
    }
    let peak_vram_bytes = metadata.get("peak_vram_bytes").map(|v| v.parse::<u64>().map_err(|_| "invalid peak_vram_bytes".to_string())).transpose()?;
    if peak_vram_bytes == Some(0) { return Err("peak_vram_bytes must be positive or omitted".into()); }
    if peak_vram_bytes.is_some() && !metadata.contains_key("vram_method") { return Err("vram_method required with peak_vram_bytes".into()); }
    let cold_start_ms = metadata.get("cold_start_ms").map(|v| positive_number(v, "cold_start_ms")).transpose()?;
    Ok(Run { metadata, frames_ms, peak_vram_bytes, cold_start_ms })
}
fn validate_comparable(runs: &[Run]) -> Result<(), String> {
    let Some(first) = runs.first() else { return Err("no runs".into()) };
    let mut names = HashSet::new();
    for r in runs {
        if !names.insert(&r.metadata["renderer"]) { return Err(format!("duplicate renderer {}; analyze repetitions separately", r.metadata["renderer"])); }
        for key in MATCH_KEYS {
            if r.metadata[*key] != first.metadata[*key] { return Err(format!("incompatible metadata: {key}")); }
        }
    }
    // If reporting VRAM for multiple runs, counter collection must match.
    let methods: HashSet<_> = runs.iter().filter_map(|r| r.peak_vram_bytes.map(|_| &r.metadata["vram_method"])).collect();
    if methods.len() > 1 { return Err("incompatible metadata: vram_method".into()); }
    Ok(())
}
#[derive(Debug)]
struct Stats { fps: f64, low_1_fps: f64, low_01_fps: f64, p50: f64, p95: f64, p99: f64, stddev: f64, over_33ms_pct: f64, over_50ms_pct: f64 }
fn stats(frames: &[f64]) -> Stats {
    let mean = frames.iter().sum::<f64>() / frames.len() as f64;
    let stddev = (frames.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / frames.len() as f64).sqrt();
    let mut sorted = frames.to_vec(); sorted.sort_by(f64::total_cmp);
    // Nearest-rank percentiles, with rank starting at one.
    let percentile = |p: f64| sorted[((p * sorted.len() as f64).ceil() as usize).saturating_sub(1)];
    // FPS for the slowest ceil(N/100) and ceil(N/1000) frames, calculated
    // from total time rather than averaging instantaneous FPS values. Small
    // runs may contain only one frame in either subset.
    let slow_fps = |divisor: usize| {
        let count = (sorted.len() - 1) / divisor + 1;
        let mean = sorted[sorted.len()-count..].iter().sum::<f64>() / count as f64;
        1000. / mean
    };
    let percentage = |threshold: f64| 100. * frames.iter().filter(|&&ms| ms > threshold).count() as f64 / frames.len() as f64;
    Stats { fps: 1000. / mean, low_1_fps: slow_fps(100), low_01_fps: slow_fps(1000), p50: percentile(0.50), p95: percentile(0.95), p99: percentile(0.99), stddev, over_33ms_pct: percentage(1000. / 30.), over_50ms_pct: percentage(50.) }
}
fn main() {
    if let Err(error) = run() { eprintln!("proton-bench: {error}"); std::process::exit(1); }
}
fn run() -> Result<(), String> {
    let paths: Vec<_> = env::args().skip(1).collect();
    if paths.is_empty() { return Err("usage: proton-bench RUN.csv [RUN.csv ...] (see docs/benchmarking.md)".into()); }
    let runs = paths.iter().map(|path| {
        let data = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        parse(&data).map_err(|e| format!("{path}: {e}"))
    }).collect::<Result<Vec<_>,_>>()?;
    validate_comparable(&runs)?;
    println!("renderer\trevision\tframes\tfps\t1pct_low_fps\t0.1pct_low_fps\tp50_ms\tp95_ms\tp99_ms\tstddev_ms\tover_33.33ms_pct\tover_50ms_pct\tpeak_vram_bytes\tcold_start_ms");
    for r in runs {
        let s = stats(&r.frames_ms);
        let vram = r.peak_vram_bytes.map(|n| n.to_string()).unwrap_or_else(|| "unavailable".into());
        let cold = r.cold_start_ms.map(|n| format!("{n:.2}")).unwrap_or_else(|| "unavailable".into());
        println!("{}\t{}\t{}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{}\t{}", r.metadata["renderer"], r.metadata["renderer_revision"], r.frames_ms.len(), s.fps, s.low_1_fps, s.low_01_fps, s.p50, s.p95, s.p99, s.stddev, s.over_33ms_pct, s.over_50ms_pct, vram, cold);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const RUN: &str = "# renderer=Proton\n# renderer_revision=abc\n# device=d\n# driver=v\n# minecraft=m\n# world=w\n# camera_path=c\n# resolution=r\n# render_distance=8\n# quality=q\n# capture_method=method\n# thermal_state=stable\nframe_ms\n10\n20\n30\n";
    #[test]
    fn stats_and_metadata_validation() {
        let a = parse(RUN).unwrap(); let s = stats(&a.frames_ms);
        assert_eq!(s.fps, 50.); assert_eq!(s.p50, 20.); assert_eq!(s.p95, 30.);
        let b = parse(&RUN.replace("Proton", "Other")).unwrap();
        assert!(validate_comparable(&[a,b]).is_ok());
        let a = parse(RUN).unwrap(); let b = parse(&RUN.replace("Proton", "Other").replace("# device=d", "# device=other")).unwrap();
        assert!(validate_comparable(&[a,b]).is_err());
    }
    #[test]
    fn slow_frames_and_stutter_thresholds() {
        let mut frames = vec![10.; 1000];
        frames[0] = 100.;
        frames[1] = 50.;
        frames[2] = 40.;
        let s = stats(&frames);
        assert!((s.low_1_fps - 1000. / 26.).abs() < 1e-10);
        assert_eq!(s.low_01_fps, 10.);
        assert!((s.over_33ms_pct - 0.3).abs() < 1e-10);
        assert!((s.over_50ms_pct - 0.1).abs() < 1e-10);
        let single = stats(&[25.]);
        assert_eq!(single.low_1_fps, 40.);
        assert_eq!(single.low_01_fps, 40.);
    }
    #[test]
    fn rejects_invalid_samples_and_metadata() {
        assert!(parse(&RUN.replace("\n10\n", "\nNaN\n")).is_err());
        assert!(parse(&RUN.replace("\n10\n", "\n0\n")).is_err());
        assert!(parse(&RUN.replace("# device=d\n", "")).is_err());
        assert!(parse(&RUN.replace("# device=d\n", "# device=d\n# device=d\n")).is_err());
        assert!(parse(&RUN.replace("frame_ms", "# peak_vram_bytes=1024\nframe_ms")).is_err());
    }
}
