use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateDestination {
    pub destination: String,
    pub kept_index: usize,
    pub kept_source: String,
    pub dropped_index: usize,
    pub dropped_source: String,
    pub dropped_animated: bool,
}

#[derive(Default)]
pub(super) struct Mapping {
    pub canonical_map: Vec<Option<u16>>,
    pub primary_joint_by_bone: BTreeMap<u16, usize>,
    pub unmapped_joints: Vec<String>,
    pub unmapped_animated_joints: Vec<String>,
    pub duplicate_destinations: Vec<DuplicateDestination>,
}

// Inspect source samples before downsampling, ROM clamping or IK. Inherited
// world movement is not animation on a local channel. q and -q are identical.
fn animated(parsed: &ParsedMotion, index: usize) -> bool {
    let offset = parsed.joints[index].offset;
    let first = parsed.frames[0][index];
    parsed.frames[1..].iter().any(|row| {
        let sample = row[index];
        !sample
            .local_pos
            .unwrap_or(offset)
            .abs_diff_eq(first.local_pos.unwrap_or(offset), 1e-6)
            || (!sample.local_rot.abs_diff_eq(first.local_rot, 1e-6)
                && !sample.local_rot.abs_diff_eq(-first.local_rot, 1e-6))
    })
}

fn destination(name: &str) -> Result<u16, MotionImportError> {
    bone_name_to_id(name)
        .ok_or_else(|| MotionImportError::InvalidFormat(format!("unknown canonical bone '{name}'")))
}

pub(super) fn resolve(
    parsed: &ParsedMotion,
    opts: &MotionImportOptions,
) -> Result<Mapping, MotionImportError> {
    if parsed
        .frames
        .iter()
        .any(|row| row.len() != parsed.joints.len())
    {
        return Err(MotionImportError::InvalidFormat(
            "frame width differs from joint count".into(),
        ));
    }
    for source in opts.joint_map.keys() {
        if parsed.joints.iter().filter(|j| &j.name == source).count() != 1 {
            return Err(MotionImportError::InvalidFormat(format!(
                "expected exactly one joint named '{source}'"
            )));
        }
    }

    let mut result = Mapping::default();
    for (index, joint) in parsed.joints.iter().enumerate() {
        if joint.parent.is_some_and(|p| p >= index) {
            return Err(MotionImportError::InvalidFormat(format!(
                "invalid parent of '{}'",
                joint.name
            )));
        }
        let bone = match opts.joint_map.get(&joint.name) {
            Some(name) => Some(destination(name)?),
            None => map_source_joint_to_canonical(&joint.name),
        };
        result.canonical_map.push(bone);
        if let Some(id) = bone {
            let kept = *result.primary_joint_by_bone.entry(id).or_insert(index);
            if kept != index {
                result.duplicate_destinations.push(DuplicateDestination {
                    destination: bone_id_to_name(id).expect("registry bone").into(),
                    kept_index: kept,
                    kept_source: parsed.joints[kept].name.clone(),
                    dropped_index: index,
                    dropped_source: joint.name.clone(),
                    dropped_animated: animated(parsed, index),
                });
            }
        } else {
            result.unmapped_joints.push(joint.name.clone());
            if animated(parsed, index) {
                result.unmapped_animated_joints.push(joint.name.clone());
            }
        }
    }
    for chain in &opts.required_chains {
        if chain.is_empty() {
            return Err(MotionImportError::InvalidFormat(
                "empty required chain".into(),
            ));
        }
        let mut previous = None;
        for name in chain {
            let id = destination(name)?;
            let Some(&index) = result.primary_joint_by_bone.get(&id) else {
                return Err(MotionImportError::InvalidFormat(format!(
                    "required chain missing '{name}', unmapped animated joints: {:?}",
                    result.unmapped_animated_joints
                )));
            };
            if let Some(duplicate) = result
                .duplicate_destinations
                .iter()
                .find(|d| &d.destination == name)
            {
                return Err(MotionImportError::InvalidFormat(format!(
                    "ambiguous required destination '{name}' from '{}' and '{}'",
                    duplicate.kept_source, duplicate.dropped_source
                )));
            }
            if let Some(ancestor) = previous {
                let mut parent = parsed.joints[index].parent;
                while parent.is_some() && parent != Some(ancestor) {
                    parent = parent.and_then(|p| parsed.joints[p].parent);
                }
                if parent.is_none() {
                    return Err(MotionImportError::InvalidFormat(format!(
                        "disconnected required chain at '{name}'"
                    )));
                }
            }
            previous = Some(index);
        }
    }
    Ok(result)
}
