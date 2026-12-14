//! Read-only DX12 diagnostics. The current preset is the only source of geometry.
use super::*;
use backlot_native::{
    dx12_overlay::InspectMesh, OverlayColor as Color, OverlayCommand, OverlayDrawList,
};

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(super) enum View {
    #[default]
    Off,
    Arm,
    Leg,
}

impl View {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Arm => "Forearm + hand",
            Self::Leg => "Shin + foot",
        }
    }
}

impl Bodies {
    fn inspection_mesh(&self) -> Option<&Arc<InspectMesh>> {
        let package = self.presets[self.choice].package.as_ref()?;
        match self.view {
            View::Off => None,
            View::Arm => package.arm.as_ref(),
            View::Leg => package.leg.as_ref(),
        }
    }
}

impl<B: GameBridge> RuntimeHost<B> {
    pub(super) fn inspect_action(&mut self, rotate: bool) {
        let b = &mut self.bodies;
        let result = if rotate {
            b.degrees = (b.degrees + 30) % 360;
            if b.view == View::Off {
                "Rotation set (off)"
            } else {
                "Rotated 30 deg"
            }
        } else {
            b.view = match b.view {
                View::Off => View::Arm,
                View::Arm => View::Leg,
                View::Leg => View::Off,
            };
            b.view.label()
        };
        let event = Event::new(
            "body_fit",
            if rotate {
                "Rotate mesh"
            } else {
                "Inspect mesh"
            },
            if b.view != View::Off && b.inspection_mesh().is_none() {
                "Part unavailable"
            } else {
                result
            },
            [EntityHandle::INVALID; 2],
            &b.presets[b.choice].name,
        );
        self.log_body_event(event);
    }

    pub(crate) fn draw_inspection(&self, dl: &mut OverlayDrawList, width: u32, height: u32) {
        let b = &self.bodies;
        // Leave a 20 px gutter after the F4 drawer and 24 px around the viewport.
        let x = 484.;
        let side = (width as f32 - x - 48.)
            .min(height as f32 - 210.)
            .min(900.)
            .floor();
        if b.view == View::Off || side < 320. {
            return;
        }
        let w = side + 24.;
        let left = x + 12.;
        let preset = &b.presets[b.choice];
        dl.push_filled_rect(x, 24., w, side + 162., Color::PANEL_BG);
        dl.push_filled_rect(x, 24., w, 30., Color::HEADER_BG);
        dl.push_rect_outline(x, 24., w, side + 162., 1.5, Color::ACCENT);
        dl.push_text(left, 33., 1., Color::CYAN, "MESH INSPECTOR   /   DX12 ONLY");
        let limit = (side / 8.) as usize;
        let mut title = preset.name.chars().take(limit).collect::<String>();
        if title.len() < preset.name.len() {
            title.truncate(title.char_indices().nth(limit - 3).unwrap().0);
            title.push_str("...");
        }
        dl.push_text(left, 63., 1., Color::WHITE, title);
        dl.push_text(
            left,
            83.,
            1.,
            Color::CYAN,
            format!("{}   /   {} deg", b.view.label(), b.degrees),
        );
        dl.push_filled_rect(left, 104., side, side, Color::rgba(25, 34, 48, 245));
        if let Some(mesh) = b.inspection_mesh() {
            dl.commands.push(OverlayCommand::Inspect {
                mesh: Arc::clone(mesh),
                rect: [left, 104., side, side],
                yaw: (b.degrees as f32).to_radians(),
            });
            let triangles: usize = mesh.parts.iter().map(|p| p.indices.len() / 3).sum();
            let mut maps = 0;
            let mut dims = String::new();
            for part in &mesh.parts {
                if !part.diffuse.is_empty() {
                    use std::fmt::Write;
                    maps += 1;
                    if maps <= 3 {
                        let _ = write!(dims, "  {}x{}", part.width, part.height);
                    }
                }
            }
            if maps > 3 {
                dims.push_str(" ...");
            }
            dl.push_text(
                left,
                side + 114.,
                1.,
                Color::WHITE,
                format!("{triangles} triangles"),
            );
            dl.push_text(
                left,
                side + 132.,
                0.85,
                Color::CYAN,
                format!("Diffuse: {maps}{dims}"),
            );
        } else {
            let reason = if preset.error.is_some() {
                "Package validation failed"
            } else if preset.package.is_none() {
                "Next fit: choose an imported set"
            } else {
                "Part unavailable for this set"
            };
            dl.push_text(left + 12., 104. + side * 0.5, 1., Color::AMBER, reason);
        }
        dl.push_text(
            left,
            side + 151.,
            0.9,
            Color::AMBER,
            "Diagnostic only / Apply: proportions only",
        );
        dl.push_text(
            left,
            side + 167.,
            0.9,
            Color::AMBER,
            "Native replacement unavailable",
        );
    }
}
