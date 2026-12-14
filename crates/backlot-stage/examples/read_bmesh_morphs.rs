//! Pipe one offline .bmesh study through the stage decoder for source-offset comparisons.
use backlot_stage::{BodyMeshAsset, MAX_BMESH_BYTES};
use std::io::{self, Read};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut bytes = Vec::new();
    io::stdin()
        .take(MAX_BMESH_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let mesh = BodyMeshAsset::from_bytes(&bytes)?;
    mesh.validate()?;
    serde_json::to_writer(io::stdout().lock(), &mesh.morphs)?;
    Ok(())
}
