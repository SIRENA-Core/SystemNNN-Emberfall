//! Safe, owned frame state types converted from the `ef_frame_state` DTO.

use std::fmt;
use std::ptr;

use nnn_sys as sys;

use crate::ffi::{copy_borrowed_bytes, copied_bytes_array, copied_i32_array};

/// Mirrors `emberfall::scene::Wait`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Wait {
    Running,
    Draw,
    Overlap,
    Dialogue,
    Choice,
    Ended,
    Error,
    Movie,
    Place,
    Modal,
    NativePanel,
}

impl Wait {
    /// Converts the raw `ef_wait_kind`; unknown values return `None`.
    pub fn from_i32(value: i32) -> Option<Self> {
        match value as u32 {
            sys::EF_WAIT_RUNNING => Some(Self::Running),
            sys::EF_WAIT_DRAW => Some(Self::Draw),
            sys::EF_WAIT_OVERLAP => Some(Self::Overlap),
            sys::EF_WAIT_DIALOGUE => Some(Self::Dialogue),
            sys::EF_WAIT_CHOICE => Some(Self::Choice),
            sys::EF_WAIT_ENDED => Some(Self::Ended),
            sys::EF_WAIT_ERROR => Some(Self::Error),
            sys::EF_WAIT_MOVIE => Some(Self::Movie),
            sys::EF_WAIT_PLACE => Some(Self::Place),
            sys::EF_WAIT_MODAL => Some(Self::Modal),
            sys::EF_WAIT_NATIVE_PANEL => Some(Self::NativePanel),
            _ => None,
        }
    }

    pub const fn as_i32(self) -> i32 {
        match self {
            Self::Running => sys::EF_WAIT_RUNNING as i32,
            Self::Draw => sys::EF_WAIT_DRAW as i32,
            Self::Overlap => sys::EF_WAIT_OVERLAP as i32,
            Self::Dialogue => sys::EF_WAIT_DIALOGUE as i32,
            Self::Choice => sys::EF_WAIT_CHOICE as i32,
            Self::Ended => sys::EF_WAIT_ENDED as i32,
            Self::Error => sys::EF_WAIT_ERROR as i32,
            Self::Movie => sys::EF_WAIT_MOVIE as i32,
            Self::Place => sys::EF_WAIT_PLACE as i32,
            Self::Modal => sys::EF_WAIT_MODAL as i32,
            Self::NativePanel => sys::EF_WAIT_NATIVE_PANEL as i32,
        }
    }
}

/// Mirrors `emberfall::scene::EndReason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EndReason {
    None,
    End,
    Next,
    Exit,
    ReplayComplete,
}

impl EndReason {
    /// Converts the raw `ef_end_reason_kind`; unknown values return `None`.
    pub fn from_i32(value: i32) -> Option<Self> {
        match value as u32 {
            sys::EF_END_NONE => Some(Self::None),
            sys::EF_END_END => Some(Self::End),
            sys::EF_END_NEXT => Some(Self::Next),
            sys::EF_END_EXIT => Some(Self::Exit),
            sys::EF_END_REPLAY_COMPLETE => Some(Self::ReplayComplete),
            _ => None,
        }
    }

    pub const fn as_i32(self) -> i32 {
        match self {
            Self::None => sys::EF_END_NONE as i32,
            Self::End => sys::EF_END_END as i32,
            Self::Next => sys::EF_END_NEXT as i32,
            Self::Exit => sys::EF_END_EXIT as i32,
            Self::ReplayComplete => sys::EF_END_REPLAY_COMPLETE as i32,
        }
    }
}

/// Mirrors `emberfall::scene::DrawMessage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DrawMessage {
    None,
    Window,
    RetainedMessage,
    LongBackground,
}

impl DrawMessage {
    /// Converts the raw `ef_draw_message_kind`; unknown values return `None`.
    pub fn from_i32(value: i32) -> Option<Self> {
        match value as u32 {
            sys::EF_DRAW_NONE => Some(Self::None),
            sys::EF_DRAW_WINDOW => Some(Self::Window),
            sys::EF_DRAW_RETAINED_MESSAGE => Some(Self::RetainedMessage),
            sys::EF_DRAW_LONG_BACKGROUND => Some(Self::LongBackground),
            _ => None,
        }
    }

    pub const fn as_i32(self) -> i32 {
        match self {
            Self::None => sys::EF_DRAW_NONE as i32,
            Self::Window => sys::EF_DRAW_WINDOW as i32,
            Self::RetainedMessage => sys::EF_DRAW_RETAINED_MESSAGE as i32,
            Self::LongBackground => sys::EF_DRAW_LONG_BACKGROUND as i32,
        }
    }
}

/// Selects the surface copied or borrowed from a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SurfaceKind {
    Main,
    Scene,
    Presented,
}

impl SurfaceKind {
    /// Converts the raw `ef_surface_kind`; unknown values return `None`.
    pub fn from_i32(value: i32) -> Option<Self> {
        match value as u32 {
            sys::EF_SURFACE_MAIN => Some(Self::Main),
            sys::EF_SURFACE_SCENE => Some(Self::Scene),
            sys::EF_SURFACE_PRESENTED => Some(Self::Presented),
            _ => None,
        }
    }

    pub const fn as_i32(self) -> i32 {
        match self {
            Self::Main => sys::EF_SURFACE_MAIN as i32,
            Self::Scene => sys::EF_SURFACE_SCENE as i32,
            Self::Presented => sys::EF_SURFACE_PRESENTED as i32,
        }
    }
}

/// Mirrors `nnn::SystemPayload`; unknown raw values are preserved losslessly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SystemPayload {
    Numeric,
    Named,
    Dialogue,
    Scalar,
    Selection,
    Debug,
    Unknown(i32),
}

impl SystemPayload {
    /// Converts the raw `ef_system_payload_kind`, preserving unknown values.
    pub fn from_i32(value: i32) -> Self {
        match value {
            x if x == sys::EF_PAYLOAD_NUMERIC as i32 => Self::Numeric,
            x if x == sys::EF_PAYLOAD_NAMED as i32 => Self::Named,
            x if x == sys::EF_PAYLOAD_DIALOGUE as i32 => Self::Dialogue,
            x if x == sys::EF_PAYLOAD_SCALAR as i32 => Self::Scalar,
            x if x == sys::EF_PAYLOAD_SELECTION as i32 => Self::Selection,
            x if x == sys::EF_PAYLOAD_DEBUG as i32 => Self::Debug,
            other => Self::Unknown(other),
        }
    }

    pub const fn as_i32(self) -> i32 {
        match self {
            Self::Numeric => sys::EF_PAYLOAD_NUMERIC as i32,
            Self::Named => sys::EF_PAYLOAD_NAMED as i32,
            Self::Dialogue => sys::EF_PAYLOAD_DIALOGUE as i32,
            Self::Scalar => sys::EF_PAYLOAD_SCALAR as i32,
            Self::Selection => sys::EF_PAYLOAD_SELECTION as i32,
            Self::Debug => sys::EF_PAYLOAD_DEBUG as i32,
            Self::Unknown(raw) => raw,
        }
    }
}

/// Owned wrapper around `ef_chart*` (a shared chart view).
///
/// A `Chart` produced by [`crate::Session::state`] owns its handle and frees
/// it with `ef_chart_free` on drop. The copy passed to snapshot verification
/// callbacks is borrowed from the facade and does not free it; such a copy is
/// only reachable by reference for the duration of the callback.
pub struct Chart {
    raw: *mut sys::ef_chart,
    owned: bool,
}

impl Chart {
    /// Returns whether the wrapped handle is null.
    pub fn is_null(&self) -> bool {
        self.raw.is_null()
    }

    pub(crate) unsafe fn from_raw(raw: *mut sys::ef_chart, owned: bool) -> Option<Self> {
        if raw.is_null() {
            None
        } else {
            Some(Self { raw, owned })
        }
    }
}

impl Drop for Chart {
    fn drop(&mut self) {
        if self.owned && !self.raw.is_null() {
            // SAFETY: owned handles come from FrameState DTO transfer; the C++
            // free is delete on an ef_chart allocated by fill_frame_state.
            unsafe { sys::ef_chart_free(self.raw) };
            self.raw = ptr::null_mut();
        }
    }
}

impl fmt::Debug for Chart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Chart")
            .field("raw", &self.raw)
            .field("owned", &self.owned)
            .finish()
    }
}

/// Dialogue metadata; byte strings keep the original game encoding.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DialogueState {
    pub script: Vec<u8>,
    pub speaker: Vec<u8>,
    pub raw_bytes: Vec<u8>,
    pub display_bytes: Vec<u8>,
    pub message_id: u32,
    pub table_index: u32,
    pub command: u32,
    pub layout_command: u32,
    pub sequence: u64,
    pub window_type: i32,
    pub font_type: i32,
    pub effect_type: i32,
    pub window_visible: bool,
}

/// Pending selection descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Selection {
    pub options: Vec<Vec<u8>>,
    pub messages: Vec<Vec<u8>>,
    pub time_limit: i32,
    pub auto_select: i32,
    pub special: i32,
    pub serial: i32,
}

/// One row of a script modal (shop / catalog / config list).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModalRow {
    pub id: i32,
    pub flags: i32,
    pub label: Vec<u8>,
    pub asset: Vec<u8>,
    pub detail: Vec<u8>,
}

/// Pending script modal state.
#[derive(Debug)]
pub struct Modal {
    pub mode: i32,
    pub return_mode: Option<i32>,
    pub request: i32,
    pub arguments: Vec<i32>,
    pub text: Vec<Vec<u8>>,
    pub byte_limits: Vec<i32>,
    pub page: i32,
    pub pages: i32,
    pub group: i32,
    pub selection: i32,
    pub balance: i32,
    pub rows: Vec<ModalRow>,
    pub chart: Option<Chart>,
}

/// Owned deep copy of the native `ef_frame_state`.
#[derive(Debug)]
pub struct FrameState {
    pub wait: Wait,
    pub end_reason: EndReason,
    pub script: Vec<u8>,
    pub error: String,
    pub word: u32,
    pub dialogue: DialogueState,
    pub remaining_frames: u32,
    pub choice_limit_ms: u32,
    pub choice_remaining_ms: u32,
    pub choice_timed_out: bool,
    pub config_mask: i32,
    pub demo_mode: i32,
    pub script_cursor: i32,
    pub script_mouse: i32,
    pub film_name: Vec<u8>,
    pub story_name: Vec<u8>,
    pub movie: u32,
    pub selection: Option<Selection>,
    pub modal: Option<Modal>,
}

impl FrameState {
    /// Converts an owned DTO and transfers ownership of its chart handle (if
    /// any) into the returned state. The DTO's chart pointer is detached so
    /// that `ef_frame_state_free` will not double-free it.
    pub(crate) unsafe fn take_from(dto: &mut sys::ef_frame_state) -> FrameState {
        let chart = if dto.has_modal != 0 {
            dto.modal.chart
        } else {
            ptr::null_mut()
        };
        let state = Self::convert(dto, chart, true);
        dto.modal.chart = ptr::null_mut();
        state
    }

    /// Converts a borrowed DTO passed to a snapshot verification callback. The
    /// chart handle stays owned by the facade (the returned state must not
    /// outlive the callback invocation).
    pub(crate) unsafe fn from_borrowed(raw: *const sys::ef_frame_state) -> FrameState {
        let dto = &*raw;
        let chart = if dto.has_modal != 0 {
            dto.modal.chart
        } else {
            ptr::null_mut()
        };
        Self::convert(dto, chart, false)
    }

    unsafe fn convert(
        dto: &sys::ef_frame_state,
        chart: *mut sys::ef_chart,
        chart_owned: bool,
    ) -> FrameState {
        let mut error = String::from_utf8_lossy(&copy_borrowed_bytes(&dto.error)).into_owned();
        let wait = match Wait::from_i32(dto.wait) {
            Some(wait) => wait,
            None => {
                if error.is_empty() {
                    error = format!("unknown wait kind {}", dto.wait);
                } else {
                    error.push_str(&format!(" (unknown wait kind {})", dto.wait));
                }
                Wait::Error
            }
        };

        let d = &dto.dialogue;
        let dialogue = DialogueState {
            script: copy_borrowed_bytes(&d.script),
            speaker: copy_borrowed_bytes(&d.speaker),
            raw_bytes: copy_borrowed_bytes(&d.raw_bytes),
            display_bytes: copy_borrowed_bytes(&d.display_bytes),
            message_id: d.message_id,
            table_index: d.table_index,
            command: d.command,
            layout_command: d.layout_command,
            sequence: d.sequence,
            window_type: d.window_type,
            font_type: d.font_type,
            effect_type: d.effect_type,
            window_visible: d.window_visible != 0,
        };

        let selection = if dto.has_selection != 0 {
            let s = &dto.selection;
            Some(Selection {
                options: copied_bytes_array(s.options, s.option_count),
                messages: copied_bytes_array(s.messages, s.message_count),
                time_limit: s.time_limit,
                auto_select: s.auto_select,
                special: s.special,
                serial: s.serial,
            })
        } else {
            None
        };

        let modal = if dto.has_modal != 0 {
            let m = &dto.modal;
            let rows = if m.rows.is_null() || m.row_count == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(m.rows, m.row_count as usize)
                    .iter()
                    .map(|row| ModalRow {
                        id: row.id,
                        flags: row.flags,
                        label: copy_borrowed_bytes(&row.label),
                        asset: copy_borrowed_bytes(&row.asset),
                        detail: copy_borrowed_bytes(&row.detail),
                    })
                    .collect()
            };
            Some(Modal {
                mode: m.mode,
                return_mode: (m.has_return_mode != 0).then_some(m.return_mode),
                request: m.request,
                arguments: copied_i32_array(m.arguments, m.argument_count),
                text: copied_bytes_array(m.text, m.text_count),
                byte_limits: copied_i32_array(m.byte_limits, m.byte_limit_count),
                page: m.page,
                pages: m.pages,
                group: m.group,
                selection: m.selection,
                balance: m.balance,
                rows,
                chart: Chart::from_raw(chart, chart_owned),
            })
        } else {
            None
        };

        FrameState {
            wait,
            end_reason: EndReason::from_i32(dto.end_reason).unwrap_or(EndReason::None),
            script: copy_borrowed_bytes(&dto.script),
            error,
            word: dto.word,
            dialogue,
            remaining_frames: dto.remaining_frames,
            choice_limit_ms: dto.choice_limit_ms,
            choice_remaining_ms: dto.choice_remaining_ms,
            choice_timed_out: dto.choice_timed_out != 0,
            config_mask: dto.config_mask,
            demo_mode: dto.demo_mode,
            script_cursor: dto.script_cursor,
            script_mouse: dto.script_mouse,
            film_name: copy_borrowed_bytes(&dto.film_name),
            story_name: copy_borrowed_bytes(&dto.story_name),
            movie: dto.movie,
            selection,
            modal,
        }
    }
}
