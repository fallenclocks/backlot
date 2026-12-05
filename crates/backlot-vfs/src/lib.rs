//! Virtual asset mounting, load-time `.meta`/`.ymt` record delta patching, MLO occlusion
//! carve-outs, deterministic BOS-style world swaps, and boot-time RAGE pool auto-scaling.
//!
//! Strictly adheres to Guardrail #1: zero live-RAM `parManager` mutation; all record patches
//! apply at load/parse time over immutable [`VfsMountSnapshot`] views before RAGE bakes physics
//! or GPU buffers.

pub mod delta;
pub mod fi_device;
pub mod mount;
pub mod pools;
pub mod world;

pub use delta::{
    patch_rage_xml_preserving_tree, MetaDocError, MetaDocument, MetaPatchDomain, MetaPatchOp,
    MetaPatchReport, MetaPatchSpec,
};
pub use fi_device::{
    parse_rsc7_header, BacklotFiDevice, PendingMetaPatchRule, Rsc7PageInfo, RSC7_MAGIC,
};
pub use mount::{
    normalize_virtual_path, validate_relative_source_path, VfsConflict, VfsError, VfsMountBuilder,
    VfsMountEntry, VfsMountSnapshot, VfsMountSpec, VfsOrigin, MAX_VFS_FILE_BYTES,
};
pub use pools::{AutoPoolAdjuster, PoolAdjustmentPlan, PoolHintSpec, PoolKind};
pub use world::{
    apply_mlo_occlusion_carve_outs, MloCarveOutSpec, OcclusionBox, ResolvedWorldSwap,
    WorldSwapEngine, WorldSwapSpec,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vfs_rejects_traversal_and_resolves_priority_conflicts() {
        assert!(normalize_virtual_path("../secret.meta").is_err());
        assert!(normalize_virtual_path("C:\\Windows\\System32\\x.dll").is_err());
        assert!(normalize_virtual_path("/etc/passwd").is_err());
        assert!(normalize_virtual_path("common:/data/../secret.meta").is_err());
        assert_eq!(
            normalize_virtual_path("Common:\\Data\\Handling.meta").unwrap(),
            "common:/data/handling.meta"
        );
        assert!(validate_relative_source_path("..\\escape.ydd").is_err());
        assert!(validate_relative_source_path("/abs/path.ydd").is_err());

        let tmp = std::env::temp_dir().join(format!("backlot_vfs_mount_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("pack_a/vfs")).unwrap();
        std::fs::write(tmp.join("pack_a/vfs/test.txt"), b"from_pack_a").unwrap();

        let mut builder = VfsMountBuilder::new();
        builder
            .mount_pack_file(
                "acme.alpha",
                &tmp.join("pack_a"),
                &VfsMountSpec {
                    virtual_path: "common:/data/test.txt".into(),
                    source_path: "vfs/test.txt".into(),
                    priority: 5,
                    format: None,
                },
            )
            .unwrap();
        builder
            .mount_virtual_bytes(
                "acme.beta",
                "COMMON:/data/TEST.TXT",
                10,
                None,
                b"from_pack_beta".to_vec(),
            )
            .unwrap();

        let snap = builder.build();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap.conflicts.len(), 1);
        assert_eq!(snap.conflicts[0].winner_pack, "acme.beta");
        assert_eq!(snap.conflicts[0].overridden_pack, "acme.alpha");
        assert_eq!(
            snap.read_virtual("common:/data/test.txt").unwrap().as_deref(),
            Some(b"from_pack_beta".as_slice())
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn meta_delta_engine_composes_xml_and_json_deterministically() {
        let base_xml = r#"
        <CHandlingDataMgr>
          <Item>
            <handlingName>ADDER</handlingName>
            <fMass value="1500.0" />
            <fInitialDragCoeff value="8.0" />
          </Item>
        </CHandlingDataMgr>
        "#;
        let mut doc = MetaDocument::from_rage_xml_str(base_xml).unwrap();
        let p1 = MetaPatchSpec {
            id: "tune_mass".into(),
            domain: MetaPatchDomain::Handling,
            target_virtual_path: None,
            record_key: "ADDER".into(),
            ops: vec![
                MetaPatchOp::MultiplyField {
                    field: "fMass".into(),
                    factor: 1.2,
                },
                MetaPatchOp::AddField {
                    field: "fInitialDragCoeff".into(),
                    delta: -1.5,
                },
            ],
        };
        let p2 = MetaPatchSpec {
            id: "add_tag_and_new".into(),
            domain: MetaPatchDomain::Handling,
            target_virtual_path: None,
            record_key: "ADDER".into(),
            ops: vec![MetaPatchOp::AppendList {
                field: "flags".into(),
                value: serde_json::json!("SPORT_TUNED"),
            }],
        };

        let rep = doc.apply_patches(&[("acme.tune1", &p1), ("acme.tune2", &p2)]);
        assert_eq!(rep.applied_ops, 3);
        let rec = &doc.records["ADDER"];
        assert!((rec["fMass"].as_f64().unwrap() - 1800.0).abs() < 1e-6);
        assert!((rec["fInitialDragCoeff"].as_f64().unwrap() - 6.5).abs() < 1e-6);
        assert_eq!(rec["flags"].as_array().unwrap().len(), 1);
        assert_eq!(
            rep.winning_writers.get(&("ADDER".into(), "fMass".into())).map(String::as_str),
            Some("acme.tune1")
        );
        let xml_out = doc.to_rage_xml_string("CHandlingDataMgr");
        let reparsed = MetaDocument::from_rage_xml_str(&xml_out).unwrap();
        assert!((reparsed.records["ADDER"]["fMass"].as_f64().unwrap() - 1800.0).abs() < 1e-6);
    }

    #[test]
    fn mlo_carve_out_world_swap_and_auto_pool_adjuster() {
        let boxes = vec![
            OcclusionBox {
                name: Some("vanilla_block".into()),
                min: [-2.0, -2.0, 0.0],
                max: [2.0, 2.0, 4.0],
            },
            OcclusionBox {
                name: Some("far_block".into()),
                min: [100.0, 100.0, 0.0],
                max: [110.0, 110.0, 4.0],
            },
        ];
        let carve = MloCarveOutSpec {
            id: "beach_safehouse".into(),
            bounds_min: [-5.0, -5.0, -1.0],
            bounds_max: [5.0, 5.0, 6.0],
            ymap_paths: vec!["update:/mlo/beach.ymap".into()],
            ytyp_paths: vec![],
            ybn_paths: vec![],
            carve_occlusion_boxes: true,
            interior_name: Some("beach_safehouse_int".into()),
        };
        let (surviving, removed) = apply_mlo_occlusion_carve_outs(&boxes, &[carve]);
        assert_eq!(removed, 1);
        assert_eq!(surviving.len(), 1);
        assert_eq!(surviving[0].name.as_deref(), Some("far_block"));

        let swap = WorldSwapSpec {
            id: "palm_swap".into(),
            source_model: "prop_palm_01a".into(),
            target_models: vec!["prop_palm_fan_01a".into(), "prop_palm_sm_01a".into()],
            chance: 1.0,
            region: Some("leonida_beach".into()),
            bounds_min: None,
            bounds_max: None,
            offset_local: [0.0, 0.0, 0.25],
            rotation_deg: [0.0, 0.0, 90.0],
            scale: [1.0, 1.0, 1.0],
        };
        let engine = WorldSwapEngine::from_pack_rules([("acme.foliage", &[swap][..])]);
        let r1 = engine
            .resolve_by_name("prop_palm_01a", [12.3, -4.5, 1.0], Some("leonida_beach"))
            .unwrap();
        let r2 = engine
            .resolve_by_name("prop_palm_01a", [12.3, -4.5, 1.0], Some("leonida_beach"))
            .unwrap();
        assert_eq!(r1, r2);
        assert!(engine
            .resolve_by_name("prop_palm_01a", [12.3, -4.5, 1.0], Some("downtown"))
            .is_none());

        let hint = PoolHintSpec {
            pool: PoolKind::CEntity,
            min_capacity: 999_999,
            add_entries: 0,
        };
        let plan = AutoPoolAdjuster::compute_plan(4, 20, 2, &[hint]);
        assert_eq!(
            plan.capacities[&PoolKind::CEntity],
            PoolKind::CEntity.max_safe_capacity()
        );
        assert!(plan.clamped_pools.contains(&PoolKind::CEntity));
        assert!(!plan.to_gameconfig_patches().is_empty());
    }

    #[test]
    fn vs3_tree_preserving_xml_patch_and_lazy_fidevice_read_bulk() {
        // 1. Nested <Item> sub-elements & opening attributes survive metapeds.ymt patching.
        let metaped_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<CPedModelInfo__InitDataList>
  <!-- preserved header comment -->
  <Item type="CPedModelInfo__InitData">
    <Name>a_f_m_valtownfolk_01</Name>
    <ExpressionDictName>valtown_expr</ExpressionDictName>
    <CustomSubList>
      <Item type="ChildEntry"><ChildId value="99" /></Item>
    </CustomSubList>
    <Health value="150" />
  </Item>
</CPedModelInfo__InitDataList>
"#;
        let doc = MetaDocument::from_rage_xml_str(metaped_xml).unwrap();
        assert!(doc.records.contains_key("a_f_m_valtownfolk_01"));

        let patch = MetaPatchSpec {
            id: "set_hp_and_slot".into(),
            domain: MetaPatchDomain::Metapeds,
            target_virtual_path: Some("common:/data/metapeds.ymt".into()),
            record_key: "a_f_m_valtownfolk_01".into(),
            ops: vec![
                MetaPatchOp::SetField {
                    field: "Health".into(),
                    value: serde_json::json!(220),
                },
                MetaPatchOp::SetField {
                    field: "CustomSlotHash".into(),
                    value: serde_json::json!(314159),
                },
            ],
        };
        let (patched_xml, rep) =
            patch_rage_xml_preserving_tree(metaped_xml, &[("acme.vs3", &patch)]).unwrap();
        assert_eq!(rep.applied_ops, 2);
        assert!(patched_xml.contains("<Item type=\"CPedModelInfo__InitData\">"));
        assert!(patched_xml.contains("<ChildId value=\"99\" />"));
        assert!(patched_xml.contains("<Health value=\"220\" />"));
        assert!(patched_xml.contains("<CustomSlotHash value=\"314159\" />"));
        assert!(patched_xml.contains("<!-- preserved header comment -->"));

        // 2. Zero-alloc BacklotFiDevice serves preloaded RSC7 blobs & lazy base patches cleanly.
        let mut rsc7_blob = Vec::from([0u8; 48]);
        rsc7_blob[0..4].copy_from_slice(&RSC7_MAGIC.to_le_bytes());
        rsc7_blob[4..8].copy_from_slice(&7u32.to_le_bytes());
        rsc7_blob[8..12].copy_from_slice(&2u32.to_le_bytes());
        rsc7_blob[12..16].copy_from_slice(&1u32.to_le_bytes());
        rsc7_blob[16..].copy_from_slice(b"0123456789ABCDEF0123456789ABCDEF");

        let mut builder = VfsMountBuilder::new();
        builder
            .mount_virtual_bytes(
                "acme.vs3",
                "platform:/models/cdimages/bare_body.ydd",
                10,
                None,
                rsc7_blob,
            )
            .unwrap();
        let snap = builder.build();

        let mut lazy = std::collections::BTreeMap::new();
        lazy.insert(
            "common:/data/metapeds.ymt".to_string(),
            vec![PendingMetaPatchRule {
                virtual_path: "common:/data/metapeds.ymt".into(),
                pack_id: "acme.vs3".into(),
                patch,
            }],
        );

        let fi = BacklotFiDevice::new();
        assert_eq!(fi.rebuild_from_snapshot(&snap, lazy).unwrap(), 1);
        assert!(fi.has_override_or_patch("platform:/models/cdimages/bare_body.ydd"));
        assert!(fi.has_override_or_patch("common:/data/metapeds.ymt"));

        let h_ydd = fi
            .open_preloaded("platform:/models/cdimages/bare_body.ydd")
            .unwrap()
            .expect("preloaded RSC7 handle");
        let rsc = fi.rsc7_info(h_ydd).expect("RSC7 header parsed");
        assert_eq!(rsc.version, 7);
        assert!(rsc.virtual_size_bytes >= 0x4000);
        let mut chunk = [0u8; 10];
        assert_eq!(fi.read_bulk(h_ydd, 16, &mut chunk), 10);
        assert_eq!(&chunk, b"0123456789");
        assert!(fi.close(h_ydd));

        // Lazy patch must NOT shadow an unmounted file when base bytes are absent:
        assert_eq!(fi.open_with_base("common:/data/metapeds.ymt", || None).unwrap(), None);
        // When RAGE supplies real base bytes, lazy patch composes cleanly over them:
        let h_ymt = fi
            .open_with_base("common:/data/metapeds.ymt", || {
                Some(metaped_xml.as_bytes().to_vec())
            })
            .unwrap()
            .expect("lazily patched handle");
        let sz = fi.file_size(h_ymt).unwrap();
        let mut out_bytes = vec![0u8; sz];
        assert_eq!(fi.read_bulk(h_ymt, 0, &mut out_bytes), sz);
        let out_str = String::from_utf8(out_bytes).unwrap();
        assert!(out_str.contains("<Health value=\"220\" />"));
        assert!(out_str.contains("<Item type=\"CPedModelInfo__InitData\">"));
        assert!(fi.close(h_ymt));
    }
}
