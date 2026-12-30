//! The tool `list_mounts`.

use super::*;
use crate::ListMounts;

#[test]
fn each_mount_registered_is_listed_with_what_it_allows_and_the_schema_of_its_params() -> Result<(), Unheard> {
    // Catches a mount left out, one kind's capabilities or schema listed as another's, and a schema that names no
    // field, so an agent has nothing to write a parameterized mount's target by.
    let (mut harness, tool) = holding::<ListMountsTool>(ListMountsToolConfig, Vec::new())?;

    let asked = call(&mut harness, tool, &ListMounts, Caller::Owner)?;
    let Ok(MountListOutput { mounts }) = outcome(&mut harness, asked)? else {
        panic!("the mounts are listed");
    };

    let names: Vec<&str> = mounts.iter().map(|listing| listing.name.as_str()).collect();
    let expected = [
        "aether.files.assets",
        "aether.files.cache",
        "aether.files.code",
        "aether.files.save",
        "aether.files.test.tool_bucket",
    ];
    assert_eq!(names, expected);
    assert_eq!(mounts[0].capabilities, MountCapabilities::READ_ONLY);
    assert_eq!(mounts[3].capabilities, MountCapabilities::WRITTEN);
    let unit = r#"{"type":"object","additionalProperties":false}"#;
    assert_eq!(mounts[3].params_schema.as_str(), unit);
    let schema = mounts[4].params_schema.as_str();
    assert!(schema.contains(r#""bucket":{"type":"string"}"#), "{schema}");
    assert!(schema.contains(r#""required":["bucket"]"#), "{schema}");

    Ok(())
}
