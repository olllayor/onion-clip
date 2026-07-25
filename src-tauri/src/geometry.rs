//! Crop geometry shared between the cinematographer (which plans the crop) and
//! the renderer (which executes it).
//!
//! Both stages must agree on the exact scaled dimensions, otherwise crop offsets
//! computed against one frame size get applied to another. `CropPlan` carries
//! those dimensions explicitly rather than leaving them implicit in a `scale=-2:H`
//! filter.

use serde::{Deserialize, Serialize};

/// Output frame size for a 9:16 vertical clip.
pub const TARGET_WIDTH: i32 = 1080;
pub const TARGET_HEIGHT: i32 = 1920;

/// A crop window at a point in time. `timestamp` is absolute, in seconds, on the
/// source video's timeline.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct CropCoordinate {
    pub timestamp: f32,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// A complete crop plan: the frame size the coordinates were computed against,
/// plus the coordinates themselves.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct CropPlan {
    /// Even width the renderer must scale to before cropping.
    pub scaled_width: u32,
    /// Even height the renderer must scale to before cropping.
    pub scaled_height: u32,
    pub coords: Vec<CropCoordinate>,
}

/// A single frame's detected face, in coordinates normalized to `0.0..=1.0` of
/// the frame it was detected in.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceDetection {
    pub timestamp: f32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub confidence: f32,
}

/// Compute even scaled dimensions that are guaranteed to be `>=` the 1080x1920
/// target on *both* axes, preserving the source aspect ratio.
///
/// The previous implementation always scaled by the height ratio alone
/// (`1920 / video_height`), matching the old hardcoded `scale=-2:1920` ffmpeg
/// filter. For a source narrower than 9:16 (e.g. a 1080x2340 portrait clip)
/// that produced a scaled width *below* 1080, making the 1080-wide crop
/// impossible — every `crop_x` clamped to a negative bound and collapsed to
/// that negative number (see `generate_crop_coords`'s old `.max(0).min(n)`
/// bug, where `n < 0`).
///
/// Scaling by `max(TARGET_WIDTH / w, TARGET_HEIGHT / h)` instead guarantees
/// both axes end up at least at the target size, whichever axis is the
/// "tighter" constraint.
pub fn compute_scaled_dimensions(video_width: u32, video_height: u32) -> (u32, u32) {
    let w = (video_width.max(1)) as f32;
    let h = (video_height.max(1)) as f32;

    let scale = (TARGET_WIDTH as f32 / w).max(TARGET_HEIGHT as f32 / h);

    let scaled_w = round_up_even((w * scale).ceil() as i32).max(TARGET_WIDTH);
    let scaled_h = round_up_even((h * scale).ceil() as i32).max(TARGET_HEIGHT);

    (scaled_w as u32, scaled_h as u32)
}

fn round_up_even(n: i32) -> i32 {
    if n % 2 == 0 {
        n
    } else {
        n + 1
    }
}

/// Smooth face coordinates using adaptive exponential moving average. Adapts
/// smoothing based on movement velocity: fast face movement gets a higher
/// alpha (more responsive), slow movement gets a lower alpha (smoother/less
/// jittery).
pub fn smooth_coordinates(detections: Vec<FaceDetection>, base_alpha: f32) -> Vec<FaceDetection> {
    if detections.is_empty() {
        return detections;
    }

    let mut smoothed = Vec::with_capacity(detections.len());
    let mut prev = detections[0].clone();
    smoothed.push(prev.clone());

    for current in detections.iter().skip(1) {
        let prev_center_x = prev.x + prev.width / 2.0;
        let prev_center_y = prev.y + prev.height / 2.0;
        let curr_center_x = current.x + current.width / 2.0;
        let curr_center_y = current.y + current.height / 2.0;

        let dx = curr_center_x - prev_center_x;
        let dy = curr_center_y - prev_center_y;
        let velocity = (dx * dx + dy * dy).sqrt();

        let adaptive_alpha = if velocity > 0.02 {
            0.3
        } else if velocity > 0.01 {
            0.2
        } else {
            base_alpha
        };

        let smoothed_face = FaceDetection {
            timestamp: current.timestamp,
            x: prev.x * (1.0 - adaptive_alpha) + current.x * adaptive_alpha,
            y: prev.y * (1.0 - adaptive_alpha) + current.y * adaptive_alpha,
            width: prev.width * (1.0 - adaptive_alpha) + current.width * adaptive_alpha,
            height: prev.height * (1.0 - adaptive_alpha) + current.height * adaptive_alpha,
            confidence: current.confidence,
        };

        prev = smoothed_face.clone();
        smoothed.push(smoothed_face);
    }

    smoothed
}

/// Generate crop coordinates for a 9:16 vertical video from smoothed face
/// detections, against an already-agreed-upon `scaled_width`/`scaled_height`
/// (see [`compute_scaled_dimensions`]).
///
/// The clamp bound is `(scaled_dim - TARGET_dim).max(0)`, not the bare
/// `(scaled_dim - TARGET_dim)` the previous version used: if a caller ever
/// passes a `scaled_dim` smaller than the target (which should no longer
/// happen after `compute_scaled_dimensions`, but this function has no way to
/// enforce that on its own), a negative `.min(n)` bound used to silently pin
/// every coordinate to that negative number. Clamping the bound itself to
/// `>= 0` before using it as the ceiling makes `i32::clamp` panic-free and the
/// output always in-range.
pub fn generate_crop_coords(
    smoothed: Vec<FaceDetection>,
    scaled_width: u32,
    scaled_height: u32,
) -> Vec<CropCoordinate> {
    let max_x = (scaled_width as i32 - TARGET_WIDTH).max(0);
    let max_y = (scaled_height as i32 - TARGET_HEIGHT).max(0);

    smoothed
        .into_iter()
        .map(|face| {
            let face_center_x = (face.x + face.width / 2.0) * scaled_width as f32;
            let face_center_y = (face.y + face.height / 2.0) * scaled_height as f32;

            let crop_x = (face_center_x - (TARGET_WIDTH as f32 / 2.0)) as i32;
            let crop_x = crop_x.clamp(0, max_x);

            // Face positioned in the upper third of the frame for headroom.
            let crop_y = (face_center_y - (TARGET_HEIGHT as f32 / 3.0)) as i32;
            let crop_y = crop_y.clamp(0, max_y);

            CropCoordinate {
                timestamp: face.timestamp,
                x: crop_x,
                y: crop_y,
                width: TARGET_WIDTH,
                height: TARGET_HEIGHT,
            }
        })
        .collect()
}

/// Find the crop position at an absolute source-timeline `target_time` by
/// linearly interpolating between the two bracketing coordinates.
///
/// Times before the first coordinate return the first coordinate (the
/// previous implementation fell through to the *last* coordinate for this
/// case, since its loop condition could never match and it unconditionally
/// treated "no match" as "time is past the end").
fn find_crop_at_time(coords: &[CropCoordinate], target_time: f32) -> (f32, f32) {
    match coords {
        [] => (0.0, 0.0),
        [only] => (only.x as f32, only.y as f32),
        _ => {
            let first = &coords[0];
            if target_time <= first.timestamp {
                return (first.x as f32, first.y as f32);
            }

            for i in 0..coords.len() - 1 {
                let current = &coords[i];
                let next = &coords[i + 1];

                if target_time >= current.timestamp && target_time <= next.timestamp {
                    let dt = next.timestamp - current.timestamp;
                    return if dt > 0.01 {
                        let ratio = (target_time - current.timestamp) / dt;
                        let x = current.x as f32 + (next.x as f32 - current.x as f32) * ratio;
                        let y = current.y as f32 + (next.y as f32 - current.y as f32) * ratio;
                        (x, y)
                    } else {
                        (current.x as f32, current.y as f32)
                    };
                }
            }

            let last = &coords[coords.len() - 1];
            (last.x as f32, last.y as f32)
        }
    }
}

/// Segment count is roughly one per second of clip duration, clamped so the
/// ffmpeg filter expression never becomes unmanageable for very long clips nor
/// too coarse for very short ones.
const MIN_SEGMENTS: i64 = 4;
const MAX_SEGMENTS: i64 = 120;

#[derive(Clone, Copy)]
enum Axis {
    X,
    Y,
}

/// Build the ffmpeg `crop=W:H:x=...:y=...` filter for a clip, from the crop
/// coordinates the cinematographer planned.
///
/// ## Timeline conversion (read this before touching the math)
///
/// `CropCoordinate::timestamp` is **absolute** on the source video's
/// timeline. The `t` variable inside an ffmpeg filter expression is
/// **output-relative** — it starts at `0` at the first output frame, which
/// corresponds to `start_time` on the source timeline because of the
/// `-ss start_time` applied before this filter runs. Every sample point below
/// is generated in output-relative `t`, and converted to the source's
/// absolute timeline (`start_time + t`) only when looking up a coordinate via
/// [`find_crop_at_time`].
///
/// ## Expression shape
///
/// Segments are combined as a **nested if-chain over half-open intervals**,
/// not a sum of `between()` terms:
/// `if(lt(t,t1), e0, if(lt(t,t2), e1, ... eN-1))`, where
/// `e_i = v_i + (v_{i+1}-v_i)*(t-t_i)/(t_{i+1}-t_i)`.
///
/// This is unambiguous at every interior boundary by construction: exactly one
/// branch's condition can be the first `true` one for a given `t`. The
/// previous implementation summed `if(between(t,a,b), expr, 0)` across
/// segments; `between()` is inclusive at both ends, and adjacent segments
/// share an endpoint, so at each interior boundary *two* terms fired and
/// added, spiking the crop to roughly double the intended value for one
/// frame. It also omitted the `/(t_{i+1}-t_i)` denominator entirely, so the
/// crop moved the *full* per-segment delta every second instead of spreading
/// it across the segment's actual duration.
///
/// The whole expression is wrapped in `max(0,min(<bound>,...))` so a bad
/// coordinate (or floating point drift) can never produce an out-of-range
/// crop origin.
pub fn generate_crop_filter(
    coords: &[CropCoordinate],
    start_time: f32,
    duration: f32,
    scaled_width: u32,
    scaled_height: u32,
) -> String {
    let max_x = (scaled_width as i32 - TARGET_WIDTH).max(0);
    let max_y = (scaled_height as i32 - TARGET_HEIGHT).max(0);

    if coords.is_empty() || duration <= 0.01 {
        return format!(
            "crop={tw}:{th}:x='(iw-{tw})/2':y='(ih-{th})/2'",
            tw = TARGET_WIDTH,
            th = TARGET_HEIGHT
        );
    }

    let segments = (duration.round() as i64).clamp(MIN_SEGMENTS, MAX_SEGMENTS) as usize;

    // (t_rel, x, y) sample points, evenly spaced across the output timeline.
    let samples: Vec<(f32, f32, f32)> = (0..=segments)
        .map(|i| {
            let t_rel = duration * (i as f32 / segments as f32);
            let (x, y) = find_crop_at_time(coords, start_time + t_rel);
            (t_rel, x, y)
        })
        .collect();

    let x_expr = build_axis_expr(&samples, Axis::X);
    let y_expr = build_axis_expr(&samples, Axis::Y);

    format!(
        "crop={tw}:{th}:x='max(0,min({mx},{xe}))':y='max(0,min({my},{ye}))'",
        tw = TARGET_WIDTH,
        th = TARGET_HEIGHT,
        mx = max_x,
        xe = x_expr,
        my = max_y,
        ye = y_expr
    )
}

fn value_at(samples: &[(f32, f32, f32)], i: usize, axis: Axis) -> f32 {
    match axis {
        Axis::X => samples[i].1,
        Axis::Y => samples[i].2,
    }
}

fn build_axis_expr(samples: &[(f32, f32, f32)], axis: Axis) -> String {
    let n = samples.len();
    if n == 1 {
        return format_num(value_at(samples, 0, axis));
    }

    // Innermost branch covers the final segment, [t_{n-2}, +inf).
    let mut expr = segment_expr(samples, n - 2, axis);
    for i in (0..n - 2).rev() {
        let (t_next, _, _) = samples[i + 1];
        let e_i = segment_expr(samples, i, axis);
        expr = format!("if(lt(t,{}),{},{})", format_num(t_next), e_i, expr);
    }
    expr
}

/// `v_i + (v_{i+1}-v_i) * (t - t_i) / (t_{i+1} - t_i)`, valid for
/// `t` in `[t_i, t_{i+1})`. The `/(t_{i+1}-t_i)` is the denominator the
/// original renderer omitted.
fn segment_expr(samples: &[(f32, f32, f32)], i: usize, axis: Axis) -> String {
    let (t0, _, _) = samples[i];
    let (t1, _, _) = samples[i + 1];
    let v0 = value_at(samples, i, axis);
    let v1 = value_at(samples, i + 1, axis);
    let dt = t1 - t0;

    if dt <= 1e-6 || (v1 - v0).abs() < 1e-6 {
        format_num(v0)
    } else {
        format!(
            "({}+({})*(t-{})/({}))",
            format_num(v0),
            format_num(v1 - v0),
            format_num(t0),
            format_num(dt)
        )
    }
}

/// Fixed-precision formatting so the emitted expression never uses scientific
/// notation (which ffmpeg's expression parser does not understand).
fn format_num(v: f32) -> String {
    format!("{:.3}", v)
}

/// Convert seconds to an ASS subtitle timestamp (`h:mm:ss.cc`).
///
/// Negative input used to silently become `0:00:00.00` because `f32 as u32`
/// saturates at zero rather than wrapping or panicking — harmless in effect
/// (a caption can't start before the clip does) but accidental. Clamping
/// explicitly up front makes that intentional and gives it a name a test can
/// pin down.
pub fn seconds_to_ass_time(seconds: f32) -> String {
    let seconds = seconds.max(0.0);
    let hours = (seconds / 3600.0) as u32;
    let minutes = ((seconds % 3600.0) / 60.0) as u32;
    let secs = (seconds % 60.0) as u32;
    let centisecs = ((seconds % 1.0) * 100.0) as u32;
    format!("{}:{:02}:{:02}.{:02}", hours, minutes, secs, centisecs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_relative_eq;

    fn coord(timestamp: f32, x: i32, y: i32) -> CropCoordinate {
        CropCoordinate {
            timestamp,
            x,
            y,
            width: TARGET_WIDTH,
            height: TARGET_HEIGHT,
        }
    }

    fn face(timestamp: f32, x: f32, y: f32, width: f32, height: f32) -> FaceDetection {
        FaceDetection {
            timestamp,
            x,
            y,
            width,
            height,
            confidence: 1.0,
        }
    }

    // --- seconds_to_ass_time ---

    #[test]
    fn ass_time_zero() {
        assert_eq!(seconds_to_ass_time(0.0), "0:00:00.00");
    }

    #[test]
    fn ass_time_negative_clamps_to_zero() {
        assert_eq!(seconds_to_ass_time(-5.0), "0:00:00.00");
        assert_eq!(seconds_to_ass_time(-0.001), "0:00:00.00");
    }

    #[test]
    fn ass_time_sub_second() {
        assert_eq!(seconds_to_ass_time(0.25), "0:00:00.25");
    }

    #[test]
    fn ass_time_over_one_hour() {
        // 1h 1m 1.5s
        assert_eq!(seconds_to_ass_time(3661.5), "1:01:01.50");
    }

    // --- smooth_coordinates ---

    #[test]
    fn smooth_coordinates_empty_input() {
        let result = smooth_coordinates(Vec::new(), 0.1);
        assert!(result.is_empty());
    }

    #[test]
    fn smooth_coordinates_single_element_unchanged() {
        let only = face(0.0, 0.3, 0.4, 0.2, 0.2);
        let result = smooth_coordinates(vec![only.clone()], 0.1);
        assert_eq!(result.len(), 1);
        assert_relative_eq!(result[0].x, only.x);
        assert_relative_eq!(result[0].y, only.y);
    }

    #[test]
    fn smooth_coordinates_step_change_uses_high_velocity_alpha() {
        // Centers jump from (0.2,0.2) to (0.6,0.6): velocity > 0.02, so alpha=0.3.
        let detections = vec![face(0.0, 0.1, 0.1, 0.2, 0.2), face(1.0, 0.5, 0.5, 0.2, 0.2)];
        let result = smooth_coordinates(detections, 0.1);
        assert_eq!(result.len(), 2);
        // First element passes through unchanged.
        assert_relative_eq!(result[0].x, 0.1);
        // smoothed = prev*(1-0.3) + current*0.3
        assert_relative_eq!(result[1].x, 0.1 * 0.7 + 0.5 * 0.3, epsilon = 1e-6);
        assert_relative_eq!(result[1].y, 0.1 * 0.7 + 0.5 * 0.3, epsilon = 1e-6);
        assert_relative_eq!(result[1].width, 0.2, epsilon = 1e-6);
    }

    // --- compute_scaled_dimensions / generate_crop_coords ---

    #[test]
    fn scaled_dimensions_cover_target_on_both_axes_for_all_aspect_ratios() {
        let cases = [
            (1920u32, 1080u32), // landscape
            (1080u32, 2340u32), // portrait (the bug-report case)
            (1080u32, 1080u32), // square
            (2560u32, 1080u32), // ultrawide
        ];

        for (w, h) in cases {
            let (scaled_w, scaled_h) = compute_scaled_dimensions(w, h);
            assert!(
                scaled_w >= TARGET_WIDTH as u32,
                "{w}x{h}: scaled_w {scaled_w} < target"
            );
            assert!(
                scaled_h >= TARGET_HEIGHT as u32,
                "{w}x{h}: scaled_h {scaled_h} < target"
            );
            assert_eq!(scaled_w % 2, 0, "{w}x{h}: scaled_w not even");
            assert_eq!(scaled_h % 2, 0, "{w}x{h}: scaled_h not even");
        }
    }

    #[test]
    fn generate_crop_coords_never_negative_or_out_of_range() {
        let cases = [
            (1920u32, 1080u32),
            (1080u32, 2340u32),
            (1080u32, 1080u32),
            (2560u32, 1080u32),
        ];
        let positions = [
            (0.0f32, 0.0f32),
            (1.0, 1.0),
            (0.5, 0.5),
            (0.0, 1.0),
            (1.0, 0.0),
        ];

        for (w, h) in cases {
            let (scaled_w, scaled_h) = compute_scaled_dimensions(w, h);
            for (fx, fy) in positions {
                let detections = vec![face(0.0, fx, fy, 0.1, 0.1)];
                let coords = generate_crop_coords(detections, scaled_w, scaled_h);
                let c = &coords[0];
                assert!(
                    c.x >= 0 && c.x <= (scaled_w as i32 - TARGET_WIDTH),
                    "{w}x{h} @ ({fx},{fy}): x={} out of [0,{}]",
                    c.x,
                    scaled_w as i32 - TARGET_WIDTH
                );
                assert!(
                    c.y >= 0 && c.y <= (scaled_h as i32 - TARGET_HEIGHT),
                    "{w}x{h} @ ({fx},{fy}): y={} out of [0,{}]",
                    c.y,
                    scaled_h as i32 - TARGET_HEIGHT
                );
            }
        }
    }

    // --- find_crop_at_time ---

    #[test]
    fn find_crop_at_time_before_first_returns_first_not_last() {
        let coords = vec![coord(10.0, 100, 200), coord(20.0, 900, 1000)];
        let (x, y) = find_crop_at_time(&coords, 0.0);
        assert_relative_eq!(x, 100.0);
        assert_relative_eq!(y, 200.0);
    }

    #[test]
    fn find_crop_at_time_interpolates_midpoint() {
        let coords = vec![coord(0.0, 0, 0), coord(2.0, 100, 200)];
        let (x, y) = find_crop_at_time(&coords, 1.0);
        assert_relative_eq!(x, 50.0);
        assert_relative_eq!(y, 100.0);
    }

    // --- generate_crop_filter: the crop expression generator ---

    #[test]
    fn generate_crop_filter_exact_expression_for_known_coords() {
        // Two coordinates spanning a 2s clip: x goes 0->100, y goes 0->200.
        let coords = vec![coord(0.0, 0, 0), coord(2.0, 100, 200)];
        let filter = generate_crop_filter(&coords, 0.0, 2.0, 1200, 2000);

        // duration=2.0 -> segments = clamp(round(2.0), 4, 120) = 4, so 5 sample
        // points at t_rel = 0, 0.5, 1.0, 1.5, 2.0, linearly interpolated
        // against the two source coordinates: x = 0, 25, 50, 75, 100 and
        // y = 0, 50, 100, 150, 200.
        //
        // max_x = 1200 - 1080 = 120, max_y = 2000 - 1920 = 80.
        let expected_x = "if(lt(t,0.500),\
(0.000+(25.000)*(t-0.000)/(0.500)),\
if(lt(t,1.000),\
(25.000+(25.000)*(t-0.500)/(0.500)),\
if(lt(t,1.500),\
(50.000+(25.000)*(t-1.000)/(0.500)),\
(75.000+(25.000)*(t-1.500)/(0.500)))))";
        let expected_y = "if(lt(t,0.500),\
(0.000+(50.000)*(t-0.000)/(0.500)),\
if(lt(t,1.000),\
(50.000+(50.000)*(t-0.500)/(0.500)),\
if(lt(t,1.500),\
(100.000+(50.000)*(t-1.000)/(0.500)),\
(150.000+(50.000)*(t-1.500)/(0.500)))))";
        let expected = format!(
            "crop=1080:1920:x='max(0,min(120,{}))':y='max(0,min(80,{}))'",
            expected_x, expected_y
        );

        assert_eq!(filter, expected);
    }

    #[test]
    fn generate_crop_filter_empty_coords_is_static_center_crop() {
        let filter = generate_crop_filter(&[], 0.0, 10.0, 1200, 2000);
        assert_eq!(filter, "crop=1080:1920:x='(iw-1080)/2':y='(ih-1920)/2'");
    }

    #[test]
    fn generate_crop_filter_segment_count_is_duration_proportional_and_clamped() {
        // A 90s clip should use far more than 10 segments, but capped at 120.
        let coords = vec![coord(0.0, 0, 0), coord(90.0, 100, 100)];
        let filter = generate_crop_filter(&coords, 0.0, 90.0, 1200, 2000);
        // 90 segments means 91 sample points, i.e. 90 nested `if(lt(...`
        // occurrences per axis (89 interior ifs + ... let's just check the
        // if-chain is deep, not shallow like the old fixed-10 version).
        let if_count = filter.matches("if(lt(t,").count();
        assert!(
            if_count > 20,
            "expected a duration-proportional (deep) if-chain, got {if_count} ifs"
        );

        // A 500s clip must clamp to <= 120 segments, i.e. <= 119 ifs per axis
        // (238 total across x and y).
        let long_coords = vec![coord(0.0, 0, 0), coord(500.0, 100, 100)];
        let long_filter = generate_crop_filter(&long_coords, 0.0, 500.0, 1200, 2000);
        let long_if_count = long_filter.matches("if(lt(t,").count();
        assert!(
            long_if_count <= 2 * (MAX_SEGMENTS as usize - 1),
            "expected segment count clamped to {MAX_SEGMENTS}, got {long_if_count} total ifs"
        );
    }

    #[test]
    fn generate_crop_filter_never_double_fires_at_boundaries() {
        // Regression check for the old `sum of between()` bug: build a filter
        // and confirm it uses nested `if`, not a `+`-joined sum of `between()`
        // terms that double-count at shared segment endpoints.
        let coords = vec![coord(0.0, 0, 0), coord(4.0, 400, 400)];
        let filter = generate_crop_filter(&coords, 0.0, 4.0, 1600, 2400);
        assert!(
            !filter.contains("between("),
            "must not use between()-summing"
        );
        assert!(
            filter.contains("if(lt(t,"),
            "must use nested if(lt(t,...)) chain"
        );
    }
}
