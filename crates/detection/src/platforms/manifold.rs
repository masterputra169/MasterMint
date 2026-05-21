use crate::ResolvedAbi;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifoldDetection {
    pub warnings: Vec<String>,
}

pub fn is_manifold_creator(abi: &ResolvedAbi) -> bool {
    has_function(abi, "getExtensions", 0)
        || has_function(abi, "setApproveTransfer", 1)
        || has_function(abi, "registerExtension", 2)
}

pub fn detect_manifold_lazy_claim(abi: &ResolvedAbi) -> Option<ManifoldDetection> {
    if !is_manifold_creator(abi) {
        return None;
    }

    Some(ManifoldDetection {
        warnings: vec![
            "Manifold creator contract detected: lazy claim extension and instance id must be resolved before target creation".to_string(),
        ],
    })
}

fn has_function(abi: &ResolvedAbi, name: &str, expected_inputs: usize) -> bool {
    abi.functions.iter().any(|function| {
        function.name.eq_ignore_ascii_case(name) && function.inputs.len() == expected_inputs
    })
}
