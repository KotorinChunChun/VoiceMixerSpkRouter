//! 描画とヒット領域で同じ配置を使い、各候補の直下へメーターを描く。
use super::*;

fn input_status(state: &DisplayState, command: Command) -> Option<&'static str> {
    let mode = match command {
        Command::Device => Mode::Device,
        Command::Application => Mode::Application,
        Command::Browser => Mode::Browser,
        _ => return None,
    };
    if state.mode != mode {
        return Some("未選択");
    }
    if let Some(reason) = state.wait_reason {
        return Some(reason.short());
    }
    match state.phase {
        Phase::Starting => Some("準備中"),
        Phase::Waiting => Some("待機中"),
        Phase::Error
            if state
                .output_issues
                .contains(&Some(crate::state::OutputIssue::Unavailable)) =>
        {
            Some("転送停止")
        }
        Phase::Error => Some("エラー"),
        Phase::Stopped | Phase::Exited => Some("無効"),
        Phase::Running => None,
    }
}

fn output_status(state: &DisplayState, index: usize, meters: &MeterPaint) -> Option<&'static str> {
    use crate::state::OutputIssue;
    if !state.outputs[index] {
        return Some("出力OFF");
    }
    if state.mode == Mode::Stopped || matches!(state.phase, Phase::Stopped | Phase::Exited) {
        return Some("停止中");
    }
    // 全体停止時は、直前の再接続や準備が継続しているように見せない。
    if state.phase == Phase::Error && state.output_issues[index] != Some(OutputIssue::Unavailable) {
        return Some("転送停止");
    }
    if let Some(reason) = state.output_issues[index] {
        return Some(match reason {
            OutputIssue::Duplicate => "重複で休止",
            OutputIssue::Preparing => "出力準備中",
            OutputIssue::Reconnecting => "再接続中",
            OutputIssue::Unavailable => "出力不可",
        });
    }
    match state.phase {
        Phase::Starting => Some("準備中"),
        Phase::Waiting => Some("入力待ち"),
        _ if state.wait_reason.is_some() => Some("入力待ち"),
        _ if !meters.fresh || !meters.active[index + 1] => Some("測定待ち"),
        _ => None,
    }
}

unsafe fn draw_meter(
    dc: HDC,
    rect: RECT,
    bins: &[Option<f32>; BINS],
    color: u32,
    status: Option<&str>,
) {
    unsafe {
        if let Some(status) = status {
            draw_text(dc, status, rect, DT_CENTER | DT_VCENTER, 0x00aaa29c);
            return;
        }
        for (index, value) in bins.iter().enumerate() {
            let width = rect.right - rect.left;
            let left = rect.left + index as i32 * width / BINS as i32;
            let bar = RECT {
                left,
                right: rect.left + (index + 1) as i32 * width / BINS as i32 - 1,
                ..rect
            };
            fill(dc, &bar, 0x00433830);
            if let Some(value) = value {
                let height =
                    (level_height(*value) * (rect.bottom - rect.top) as f32).round() as i32;
                if height > 0 {
                    fill(
                        dc,
                        &RECT {
                            top: rect.bottom - height,
                            ..bar
                        },
                        if *value >= 1.0 { 0x004040ff } else { color },
                    );
                }
            }
        }
    }
}

pub(super) unsafe fn draw_overlay(dc: HDC, bounds: RECT, state: &DisplayState) {
    unsafe {
        fill(dc, &bounds, 0x002d241f);
        fill(dc, &RECT { right: 6, ..bounds }, 0x005ac0);
        SetBkMode(dc, TRANSPARENT);
        let small = font(12);
        let previous = SelectObject(dc, small.into());
        for (label, top) in [("設定", 8), ("入力", 35), ("出力", 82)] {
            draw_text(
                dc,
                label,
                RECT {
                    left: 18,
                    top,
                    right: 55,
                    bottom: top + 23,
                },
                DT_LEFT | DT_VCENTER,
                0x00ffffff,
            );
        }
        let meters = *LEVELS.lock().unwrap();
        for command in CONTROLS {
            let Some(rect) = control_rect(command, state.inputs) else {
                continue;
            };
            let (mut label, active) = state.control_label(command);
            let disabled = state.editing && command != Command::Show;
            fill(
                dc,
                &rect,
                if disabled {
                    0x00453c36
                } else if active {
                    0x003c73bd
                } else {
                    0x004e4036
                },
            );
            if matches!(command, Command::Output1 | Command::Output2) {
                let index = command as usize - Command::Output1 as usize;
                label = fit_output(
                    dc,
                    &state.labels[index],
                    if state.outputs[index] { "ON" } else { "OFF" },
                    rect.right - rect.left - 8,
                );
            }
            draw_text(
                dc,
                &label,
                rect,
                DT_CENTER | DT_VCENTER,
                if disabled { 0x008b8683 } else { 0x00ffffff },
            );
            if matches!(
                command,
                Command::Device | Command::Application | Command::Browser
            ) {
                let status = input_status(state, command)
                    .or_else(|| (!meters.fresh || !meters.active[0]).then_some("測定待ち"));
                draw_meter(
                    dc,
                    RECT {
                        top: INPUT_METER_RECT.top,
                        bottom: INPUT_METER_RECT.bottom - 2,
                        ..rect
                    },
                    &meters.bins[0],
                    0x0078d25d,
                    status,
                );
            } else if matches!(command, Command::Output1 | Command::Output2) {
                let index = command as usize - Command::Output1 as usize;
                let status = output_status(state, index, &meters);
                draw_meter(
                    dc,
                    RECT {
                        top: OUTPUT_METER_RECT.top,
                        bottom: OUTPUT_METER_RECT.bottom - 2,
                        ..rect
                    },
                    &meters.bins[index + 1],
                    0x00edb35c,
                    status,
                );
            }
        }
        if state.failed {
            draw_text(
                dc,
                &state.message,
                RECT {
                    left: 18,
                    top: 132,
                    right: OVERLAY_WIDTH - 12,
                    bottom: 154,
                },
                DT_LEFT | DT_VCENTER,
                0x00aab4ff,
            );
        }
        SelectObject(dc, previous);
        let _ = DeleteObject(small.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn output_reasons_are_independent_and_do_not_hide_stop_or_off() {
        use crate::state::OutputIssue::*;
        let mut settings = Settings::default();
        settings.mode = Mode::Browser;
        let mut state = DisplayState::new(&settings, Phase::Running, "", "", false);
        state.outputs = [true; 2];
        let mut meters = MeterPaint::default();
        assert_eq!(output_status(&state, 1, &meters), Some("測定待ち"));
        meters.fresh = true;
        meters.active = [true; 3];
        for (issue, label) in [
            (Duplicate, "重複で休止"),
            (Preparing, "出力準備中"),
            (Reconnecting, "再接続中"),
            (Unavailable, "出力不可"),
        ] {
            state.output_issues[1] = Some(issue);
            assert_eq!(output_status(&state, 1, &meters), Some(label));
            assert_eq!(output_status(&state, 0, &meters), None);
        }
        state.phase = Phase::Waiting;
        assert_eq!(output_status(&state, 0, &meters), Some("入力待ち"));
        assert_eq!(output_status(&state, 1, &meters), Some("出力不可"));
        state.phase = Phase::Error;
        state.output_issues[0] = Some(Reconnecting);
        assert_eq!(input_status(&state, Command::Browser), Some("転送停止"));
        assert_eq!(output_status(&state, 1, &meters), Some("出力不可"));
        assert_eq!(output_status(&state, 0, &meters), Some("転送停止"));
        state.mode = Mode::Stopped;
        state.outputs[0] = false;
        assert_eq!(output_status(&state, 0, &meters), Some("出力OFF"));
        assert_eq!(output_status(&state, 1, &meters), Some("停止中"));
    }

    #[test]
    fn settings_button_is_accented_in_rendered_overlay() {
        use windows::Win32::Graphics::Gdi::{CreateCompatibleBitmap, GetDC, GetPixel, ReleaseDC};
        let bounds = RECT {
            left: 0,
            top: 0,
            right: OVERLAY_WIDTH,
            bottom: 160,
        };
        let mut settings = Settings::default();
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, bounds.right, bounds.bottom);
            let previous = SelectObject(dc, bitmap.into());
            let rect = control_rect(Command::Show, settings.input_enabled).unwrap();
            let mut pixels = Vec::new();
            for editing in [false, true] {
                for (mode, phase) in [
                    (Mode::Stopped, Phase::Stopped),
                    (Mode::Device, Phase::Running),
                ] {
                    settings.mode = mode;
                    let state = DisplayState::new(&settings, phase, "", "", editing);
                    draw_overlay(dc, bounds, &state);
                    pixels.push(GetPixel(dc, rect.left + 2, rect.top + 2).0);
                }
            }
            SelectObject(dc, previous);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
            assert_eq!(pixels, [0x003c73bd; 4]);
        }
    }

    #[test]
    fn only_selected_input_shows_progress_or_audio_state() {
        let mut settings = Settings::default();
        settings.mode = Mode::Browser;
        for (phase, expected) in [
            (Phase::Starting, Some("準備中")),
            (Phase::Waiting, Some("待機中")),
            (Phase::Error, Some("エラー")),
            (Phase::Running, None),
        ] {
            let state = DisplayState::new(&settings, phase, "", "", false);
            assert_eq!(input_status(&state, Command::Browser), expected);
            assert_eq!(input_status(&state, Command::Device), Some("未選択"));
        }
    }
}
