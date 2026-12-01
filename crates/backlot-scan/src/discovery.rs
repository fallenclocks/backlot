use std::collections::BTreeSet;

use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind};
use serde::{Deserialize, Serialize};

use crate::{
    find_all_fast, find_ascii_string_rvas, find_msvc_rtti_vtables_with_base, find_rip_xrefs,
    pe::PeImageView, AobPattern, RttiVtableHit, ScanError, XrefHit,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SynthesizedSignature {
    pub target_rva: u32,
    pub ida_pattern: String,
    pub byte_len: usize,
    pub insn_count: usize,
    pub wildcard_count: usize,
    pub rust_snippet: String,
}

/// Synthesize the shortest unique wildcarded IDA AoB signature starting at `target_rva`
/// across all executable sections of `pe`.
pub fn synthesize_unique_signature(
    pe: &PeImageView<'_>,
    target_rva: u32,
    symbol: &str,
    max_bytes: usize,
) -> Result<SynthesizedSignature, ScanError> {
    let max_len = max_bytes.clamp(16, 128);

    let mut target_slice: Option<&[u8]> = None;
    for sec in &pe.sections {
        if !sec.is_executable() {
            continue;
        }
        let Some((base_rva, slice)) = pe.section_slice(sec) else {
            continue;
        };
        if target_rva >= base_rva {
            let rel = (target_rva - base_rva) as usize;
            if rel < slice.len() {
                target_slice = Some(&slice[rel..slice.len().min(rel + max_len)]);
                break;
            }
        }
    }

    let Some(code) = target_slice else {
        return Err(ScanError::NotFound {
            symbol: symbol.into(),
        });
    };
    if code.is_empty() {
        return Err(ScanError::NotFound {
            symbol: symbol.into(),
        });
    }

    let mut decoder = Decoder::with_ip(64, code, target_rva as u64, DecoderOptions::NONE);
    let mut tokens: Vec<Option<u8>> = Vec::with_capacity(max_len);
    let mut insn_count = 0usize;
    let mut last_match_count = 0usize;

    while decoder.can_decode() && tokens.len() < max_len {
        let insn = decoder.decode();
        if insn.is_invalid() || insn.len() == 0 {
            break;
        }
        let insn_start = (insn.ip() - target_rva as u64) as usize;
        let insn_len = insn.len();
        if insn_start + insn_len > code.len() || tokens.len() + insn_len > max_len {
            break;
        }

        let co = decoder.get_constant_offsets(&insn);
        let is_near_branch = matches!(
            insn.op0_kind(),
            OpKind::NearBranch16 | OpKind::NearBranch32 | OpKind::NearBranch64
        );
        let wildcard_disp =
            co.has_displacement() && (co.displacement_size() >= 4 || insn.is_ip_rel_memory_operand());
        let wildcard_imm =
            co.has_immediate() && (co.immediate_size() >= 4 || is_near_branch);
        let wildcard_imm2 = co.has_immediate2() && co.immediate_size2() >= 4;

        for b_idx in 0..insn_len {
            let in_disp = wildcard_disp
                && b_idx >= co.displacement_offset()
                && b_idx < co.displacement_offset() + co.displacement_size();
            let in_imm = wildcard_imm
                && b_idx >= co.immediate_offset()
                && b_idx < co.immediate_offset() + co.immediate_size();
            let in_imm2 = wildcard_imm2
                && b_idx >= co.immediate_offset2()
                && b_idx < co.immediate_offset2() + co.immediate_size2();

            if in_disp || in_imm || in_imm2 {
                tokens.push(None);
            } else {
                tokens.push(Some(code[insn_start + b_idx]));
            }
        }
        insn_count += 1;

        let non_wild = tokens.iter().filter(|t| t.is_some()).count();
        if tokens.len() >= 8 && non_wild >= 4 {
            let pat = AobPattern::from_tokens(tokens.clone());
            let mut total_hits = 0usize;
            for sec in &pe.sections {
                if !sec.is_executable() {
                    continue;
                }
                if let Some((_, sec_bytes)) = pe.section_slice(sec) {
                    total_hits += find_all_fast(&pat, sec_bytes).len();
                    if total_hits > 1 {
                        break;
                    }
                }
            }
            last_match_count = total_hits;
            if total_hits == 1 {
                let wildcard_count = tokens.iter().filter(|t| t.is_none()).count();
                let ida_pattern = format_ida_pattern(&tokens);
                let rust_snippet = format!(
                    "SignatureChain {{ symbol: \"{symbol}\", patterns: &[\"{ida_pattern}\"] }}"
                );
                return Ok(SynthesizedSignature {
                    target_rva,
                    ida_pattern,
                    byte_len: tokens.len(),
                    insn_count,
                    wildcard_count,
                    rust_snippet,
                });
            }
        }
    }

    if last_match_count > 1 {
        Err(ScanError::AmbiguousMatch {
            symbol: symbol.into(),
            count: last_match_count,
        })
    } else {
        Err(ScanError::NotFound {
            symbol: symbol.into(),
        })
    }
}

fn format_ida_pattern(tokens: &[Option<u8>]) -> String {
    tokens
        .iter()
        .map(|t| match t {
            Some(b) => format!("{b:02X}"),
            None => "?".to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryDomain {
    ScriptVm,
    Ui,
    Animation,
    Events,
    Entities,
    Camera,
    Audio,
    Input,
    PhysicsCloth,
    AppearanceWanted,
    VfsStreaming,
}

impl DiscoveryDomain {
    pub const ALL: [DiscoveryDomain; 11] = [
        Self::ScriptVm,
        Self::Ui,
        Self::Animation,
        Self::Events,
        Self::Entities,
        Self::Camera,
        Self::Audio,
        Self::Input,
        Self::PhysicsCloth,
        Self::AppearanceWanted,
        Self::VfsStreaming,
    ];

    pub fn from_str_lossy(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "script_vm" | "scriptvm" | "vm" => Some(Self::ScriptVm),
            "ui" | "menu" => Some(Self::Ui),
            "animation" | "anim" | "skeleton" => Some(Self::Animation),
            "events" | "event" => Some(Self::Events),
            "entities" | "entity" | "pools" => Some(Self::Entities),
            "camera" | "cam" => Some(Self::Camera),
            "audio" | "sound" => Some(Self::Audio),
            "input" | "pad" => Some(Self::Input),
            "physics_cloth" | "physics" | "cloth" => Some(Self::PhysicsCloth),
            "appearance_wanted" | "appearance" | "wanted" | "wearables" => {
                Some(Self::AppearanceWanted)
            }
            "vfs_streaming" | "vfs" | "streaming" | "par" => Some(Self::VfsStreaming),
            _ => None,
        }
    }

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::ScriptVm => "script_vm",
            Self::Ui => "ui",
            Self::Animation => "animation",
            Self::Events => "events",
            Self::Entities => "entities",
            Self::Camera => "camera",
            Self::Audio => "audio",
            Self::Input => "input",
            Self::PhysicsCloth => "physics_cloth",
            Self::AppearanceWanted => "appearance_wanted",
            Self::VfsStreaming => "vfs_streaming",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AnchorCatalogSpec {
    pub domain: DiscoveryDomain,
    pub strings: &'static [&'static str],
    pub rtti_queries: &'static [&'static str],
}

pub const DEFAULT_RAGE_ANCHOR_CATALOG: &[AnchorCatalogSpec] = &[
    AnchorCatalogSpec {
        domain: DiscoveryDomain::ScriptVm,
        strings: &["main", "startup", "scrThread", "scrProgram"],
        rtti_queries: &["scrThread", "GtaThread", "scrProgram"],
    },
    AnchorCatalogSpec {
        domain: DiscoveryDomain::Ui,
        strings: &[
            "pause_menu",
            "settings_menu",
            "DATABINDING",
            "UI_PROMPT",
            "UIFEED",
            "LITERAL_STRING",
        ],
        rtti_queries: &[
            "fwUi",
            "CFrontendMenuManager",
            "CScriptHud",
            "UIDataBinding",
            "UIPrompt",
        ],
    },
    AnchorCatalogSpec {
        domain: DiscoveryDomain::Animation,
        strings: &["SKEL_ROOT", "SKEL_Pelvis", "FACIAL_", "FB_Jaw", "crSkeleton"],
        rtti_queries: &[
            "crSkeleton",
            "crSkeletonData",
            "fwAnimDirector",
            "CTaskMotionPed",
            "CFragInstNM",
        ],
    },
    AnchorCatalogSpec {
        domain: DiscoveryDomain::Events,
        strings: &["CEventShocking", "CEventDamage", "CEventGroupScript"],
        rtti_queries: &[
            "CEvent",
            "CPedIntelligence",
            "CShockingEventsManager",
            "CEventGroupScript",
        ],
    },
    AnchorCatalogSpec {
        domain: DiscoveryDomain::Entities,
        strings: &["CPed", "CVehicle", "CObject", "fwBasePool"],
        rtti_queries: &["CPed", "CVehicle", "CObject", "CEntity", "fwBasePool"],
    },
    AnchorCatalogSpec {
        domain: DiscoveryDomain::Camera,
        strings: &["camGameplayDirector", "camCinematicDirector"],
        rtti_queries: &[
            "camBaseCamera",
            "camGameplayDirector",
            "camCinematicDirector",
        ],
    },
    AnchorCatalogSpec {
        domain: DiscoveryDomain::Audio,
        strings: &[
            "audSpeechAudioEntity",
            "audRadioAudioEntity",
            "audNorthAudioEngine",
            ".awc",
        ],
        rtti_queries: &[
            "audEntity",
            "audSpeechAudioEntity",
            "audRadioAudioEntity",
            "audNorthAudioEngine",
        ],
    },
    AnchorCatalogSpec {
        domain: DiscoveryDomain::Input,
        strings: &["CControlMgr"],
        rtti_queries: &["CControl", "ioValue", "CControlMgr"],
    },
    AnchorCatalogSpec {
        domain: DiscoveryDomain::PhysicsCloth,
        strings: &["characterCloth", "phBoundComposite"],
        rtti_queries: &["characterCloth", "phInst", "phBoundComposite"],
    },
    AnchorCatalogSpec {
        domain: DiscoveryDomain::AppearanceWanted,
        strings: &["CPedProp", "CWanted", "CShopPedApparel"],
        rtti_queries: &["CPedProp", "CWanted", "CShopPedApparel"],
    },
    AnchorCatalogSpec {
        domain: DiscoveryDomain::VfsStreaming,
        strings: &[
            "fiDevice",
            "fiPackfile",
            "CDataFileMgr",
            "CStreaming",
            "parManager",
            "gameconfig.xml",
        ],
        rtti_queries: &[
            "fiDevice",
            "fiPackfile",
            "CDataFileMgr",
            "CStreaming",
            "parManager",
            "fwBasePool",
        ],
    },
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StringAnchorHit {
    pub query: String,
    pub string_rva: u32,
    pub xrefs: Vec<XrefHit>,
    pub one_hop_callees: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainAnchorReport {
    pub domain: DiscoveryDomain,
    pub string_hits: Vec<StringAnchorHit>,
    pub rtti_vtables: Vec<RttiVtableHit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnchorDumpReport {
    pub schema_version: u32,
    pub time_date_stamp: u32,
    pub size_of_image: u32,
    pub actual_image_base: u64,
    pub domains: Vec<DomainAnchorReport>,
}

/// Scan a PE32+ image across the requested `DiscoveryDomain`s for `.rdata` strings, RIP xrefs,
/// 1-hop `CALL rel32` callees around xrefs, and MSVC RTTI vtables.
pub fn scan_pe_anchors(
    pe: &PeImageView<'_>,
    actual_image_base: u64,
    domains: &[DiscoveryDomain],
    max_xrefs_per_string: usize,
) -> AnchorDumpReport {
    let mut domain_reports = Vec::with_capacity(domains.len());
    let mut unique_domains = BTreeSet::new();

    for &domain in domains {
        if !unique_domains.insert(domain) {
            continue;
        }
        let Some(spec) = DEFAULT_RAGE_ANCHOR_CATALOG
            .iter()
            .find(|c| c.domain == domain)
        else {
            continue;
        };

        let mut string_hits = Vec::new();
        for &query in spec.strings {
            let rvas = find_ascii_string_rvas(pe, query);
            for str_rva in rvas {
                let mut xrefs = find_rip_xrefs(pe, str_rva);
                if max_xrefs_per_string > 0 && xrefs.len() > max_xrefs_per_string {
                    xrefs.truncate(max_xrefs_per_string);
                }
                let mut callee_set = BTreeSet::new();
                for xref in &xrefs {
                    collect_one_hop_callees(pe, xref.instr_rva, &mut callee_set);
                }
                string_hits.push(StringAnchorHit {
                    query: query.to_string(),
                    string_rva: str_rva,
                    xrefs,
                    one_hop_callees: callee_set.into_iter().collect(),
                });
            }
        }

        let mut seen_vtables = BTreeSet::new();
        let mut rtti_vtables = Vec::new();
        for &query in spec.rtti_queries {
            for hit in find_msvc_rtti_vtables_with_base(pe, actual_image_base, query, 64) {
                if seen_vtables.insert(hit.vtable_rva) {
                    rtti_vtables.push(hit);
                }
            }
        }

        domain_reports.push(DomainAnchorReport {
            domain,
            string_hits,
            rtti_vtables,
        });
    }

    AnchorDumpReport {
        schema_version: 1,
        time_date_stamp: pe.time_date_stamp,
        size_of_image: pe.size_of_image,
        actual_image_base,
        domains: domain_reports,
    }
}

fn collect_one_hop_callees(pe: &PeImageView<'_>, instr_rva: u32, out: &mut BTreeSet<u32>) {
    for sec in &pe.sections {
        if !sec.is_executable() {
            continue;
        }
        let Some((base_rva, slice)) = pe.section_slice(sec) else {
            continue;
        };
        let end_rva = base_rva.saturating_add(slice.len() as u32);
        if instr_rva < base_rva || instr_rva >= end_rva {
            continue;
        }

        // Forward aligned decode starting at `instr_rva` up to +96 bytes.
        let fwd_start = (instr_rva - base_rva) as usize;
        let fwd_end = slice.len().min(fwd_start + 96);
        let mut decoder =
            Decoder::with_ip(64, &slice[fwd_start..fwd_end], instr_rva as u64, DecoderOptions::NONE);
        while decoder.can_decode() {
            let insn = decoder.decode();
            if insn.is_invalid() || insn.len() == 0 {
                break;
            }
            if insn.mnemonic() == Mnemonic::Call
                && matches!(
                    insn.op0_kind(),
                    OpKind::NearBranch16 | OpKind::NearBranch32 | OpKind::NearBranch64
                )
            {
                if let Ok(target_rva) = u32::try_from(insn.near_branch_target()) {
                    if is_rva_in_executable_section(pe, target_rva) {
                        out.insert(target_rva);
                    }
                }
            }
        }

        // Scan up to 32 bytes before `instr_rva` for candidate `E8 rel32` calls into executable sections.
        let back_start = fwd_start.saturating_sub(32);
        for off in back_start..fwd_start {
            if off + 5 <= fwd_start && slice[off] == 0xE8 {
                let disp =
                    i32::from_le_bytes([slice[off + 1], slice[off + 2], slice[off + 3], slice[off + 4]]);
                let next_rva = base_rva.wrapping_add((off + 5) as u32);
                let target_rva = next_rva.wrapping_add_signed(disp);
                if is_rva_in_executable_section(pe, target_rva) {
                    out.insert(target_rva);
                }
            }
        }
        break;
    }
}

fn is_rva_in_executable_section(pe: &PeImageView<'_>, rva: u32) -> bool {
    pe.sections.iter().any(|s| {
        s.is_executable()
            && rva >= s.virtual_address
            && rva < s.virtual_address.saturating_add(s.mapped_len())
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StructFieldDiff {
    pub offset: usize,
    pub size: u8,
    pub before_u64: u64,
    pub after_u64: u64,
    pub before_f32: Option<f32>,
    pub after_f32: Option<f32>,
}

fn finite_f32_from_bits(bits: u32) -> Option<f32> {
    let f = f32::from_bits(bits);
    (f.is_finite() && (f == 0.0 || (f.abs() >= 1e-6 && f.abs() <= 1e7))).then_some(f)
}

/// Diff two raw memory snapshots (`before` vs `after`) in 4-byte aligned slots (plus 8-byte
/// coalescing when adjacent aligned slots changed and look pointer-like) and trailing bytes.
pub fn diff_struct_snapshots(before: &[u8], after: &[u8], base_offset: usize) -> Vec<StructFieldDiff> {
    let common_len = before.len().min(after.len());
    let mut diffs = Vec::new();
    let aligned_end = common_len & !3;
    let mut off = 0usize;

    while off < aligned_end {
        let b4 = u32::from_le_bytes([before[off], before[off + 1], before[off + 2], before[off + 3]]);
        let a4 = u32::from_le_bytes([after[off], after[off + 1], after[off + 2], after[off + 3]]);
        if b4 == a4 {
            off += 4;
            continue;
        }

        // Check if an 8-byte aligned QWORD changed and looks like a pointer / 64-bit value.
        if (off & 7) == 0 && off + 8 <= aligned_end {
            let b_hi = u32::from_le_bytes([
                before[off + 4],
                before[off + 5],
                before[off + 6],
                before[off + 7],
            ]);
            let a_hi = u32::from_le_bytes([
                after[off + 4],
                after[off + 5],
                after[off + 6],
                after[off + 7],
            ]);
            let b8 = ((b_hi as u64) << 32) | (b4 as u64);
            let a8 = ((a_hi as u64) << 32) | (a4 as u64);
            let looks_ptr_pair = (b_hi != a_hi && (b_hi >= 0x100 || a_hi >= 0x100))
                || (b_hi == a_hi && (0x0001..=0x7FFF).contains(&b_hi));
            if looks_ptr_pair {
                diffs.push(StructFieldDiff {
                    offset: base_offset + off,
                    size: 8,
                    before_u64: b8,
                    after_u64: a8,
                    before_f32: None,
                    after_f32: None,
                });
                off += 8;
                continue;
            }
        }

        diffs.push(StructFieldDiff {
            offset: base_offset + off,
            size: 4,
            before_u64: b4 as u64,
            after_u64: a4 as u64,
            before_f32: finite_f32_from_bits(b4),
            after_f32: finite_f32_from_bits(a4),
        });
        off += 4;
    }

    for tail_off in aligned_end..common_len {
        if before[tail_off] != after[tail_off] {
            diffs.push(StructFieldDiff {
                offset: base_offset + tail_off,
                size: 1,
                before_u64: before[tail_off] as u64,
                after_u64: after[tail_off] as u64,
                before_f32: None,
                after_f32: None,
            });
        }
    }

    diffs
}
