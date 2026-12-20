//! LightGBM v4 single-output regression, including categorical bitsets and
//! the StandardScaler/RobustScaler metadata appended by vernesong.
use std::collections::HashMap;
use std::str::FromStr;

pub const LIMIT: u64 = 64 << 20;
pub const FEATURES: &str = "success failure connect_time latency upload_mb history_upload_mb maxuploadrate_kb history_maxuploadrate_kb download_mb history_download_mb maxdownloadrate_kb history_maxdownloadrate_kb duration_minutes history_duration_minutes last_used_seconds is_udp is_tcp loss_rate cumul_loss_rate asn_feature country_feature address_feature port_feature traffic_ratio traffic_density connection_type_feature asn_hash host_hash ip_hash geoip_hash exit_region exit_asn_hash";
pub type Features = [f64; 32];

// Keep the common numeric path compact. Category ranges live in a
// side table, indexed only when the decision has its categorical flag set.
// Children range from -65536 through 65534. Their low five bits after
// shifting hold the feature slot or decision flags, keeping a split at
// 16 bytes. Categorical splits use the threshold slot for the range ID.
const SHIFT: u32 = 5;
const MASK: i32 = (1 << SHIFT) - 1;
struct Split {
    threshold: f64,
    left: i32,
    right: i32,
}
struct Tree {
    splits: Vec<Split>,
    categories: Vec<std::ops::Range<usize>>,
    bits: Vec<u32>,
    leaves: Vec<f64>,
}
pub struct Model {
    coef: f64,
    trees: Vec<Tree>,
    scales: Vec<(usize, f64, f64)>,
}
type Fields<'a> = HashMap<&'a str, &'a str>;
fn fields(text: &str) -> Fields<'_> {
    text.lines()
        .filter_map(|line| line.trim().split_once('='))
        .collect()
}
fn numbers<T: FromStr>(text: &str) -> Option<Vec<T>> {
    text.split([',', ' '])
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().ok())
        .collect()
}

impl Tree {
    #[expect(
        clippy::indexing_slicing,
        reason = "parallel split arrays have exactly n elements, category bounds are checked before use"
    )]
    fn parse(text: &str, width: usize) -> Option<Self> {
        let f = fields(text);
        let n = f.get("num_leaves")?.parse::<usize>().ok()?.checked_sub(1)?;
        if n > 65535 || f.get("is_linear").is_some_and(|v| *v != "0") {
            return None;
        }
        let leaves = numbers::<f64>(f.get("leaf_value")?)?;
        let feature = numbers::<usize>(f.get("split_feature")?)?;
        let threshold = numbers::<f64>(f.get("threshold")?)?;
        let kind = numbers::<u8>(f.get("decision_type")?)?;
        let left = numbers::<i32>(f.get("left_child")?)?;
        let right = numbers::<i32>(f.get("right_child")?)?;
        let boundaries = numbers::<usize>(f.get("cat_boundaries").copied().unwrap_or(""))?;
        let bits = numbers::<u32>(f.get("cat_threshold").copied().unwrap_or(""))?;
        if leaves.len() != n + 1
            || !leaves.iter().all(|x| x.is_finite())
            || [
                feature.len(),
                threshold.len(),
                kind.len(),
                left.len(),
                right.len(),
            ] != [n; 5]
        {
            return None;
        }
        let mut splits = Vec::with_capacity(n);
        let mut categories = Vec::new();
        for i in 0..n {
            // LightGBM assigns later node numbers to children; reject cycles at load time.
            for child in [left[i], right[i]] {
                if child < 0 {
                    leaves.get((!child) as usize)?;
                } else if child as usize <= i || child as usize >= n {
                    return None;
                }
            }
            if kind[i] > 15
                || kind[i] & 12 == 12
                || feature[i] >= width
                || !threshold[i].is_finite()
            {
                return None;
            }
            let category = if kind[i] & 1 != 0 {
                let k = threshold[i] as usize;
                if k as f64 != threshold[i] || k >= boundaries.len() {
                    return None;
                }
                let range = boundaries[k]..*boundaries.get(k + 1)?;
                bits.get(range.clone())?;
                let id = categories.len() as u32;
                categories.push(range);
                id
            } else {
                0
            };
            splits.push(Split {
                left: (left[i] << SHIFT) | feature[i] as i32,
                right: (right[i] << SHIFT) | i32::from(kind[i]),
                threshold: if kind[i] & 1 != 0 {
                    f64::from(category)
                } else {
                    threshold[i]
                },
            });
        }
        Some(Self {
            splits,
            categories,
            bits,
            leaves,
        })
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "parse validates all leaf indices, child indices and category ranges, then freezes the tree"
    )]
    fn predict(&self, features: &Features) -> f64 {
        if self.splits.is_empty() {
            return self.leaves[0];
        }
        let mut idx = 0i32;
        while idx >= 0 {
            let split = &self.splits[idx as usize];
            // parse verifies every split references a supplied input.
            let mut value = features[(split.left & MASK) as usize];
            let decision = split.right & MASK;
            let missing = decision & 12;
            let default_left = decision & 2 != 0;
            let left = if decision & 1 != 0 {
                let range = &self.categories[split.threshold as usize];
                // Rust casts finite floats towards zero. Negative fractions
                // greater than -1 truncate to bucket zero, NaN never matches.
                let category = value as usize;
                value > -1.0
                    && self.bits[range.clone()]
                        .get(category / 32)
                        .is_some_and(|word| word & (1 << (category % 32)) != 0)
            } else if missing == 0 && !value.is_nan() {
                value <= split.threshold
            } else {
                if value.is_nan() && missing != 8 {
                    value = 0.;
                }
                if (missing == 4 && value > -1e-35 && value <= 1e-35)
                    || (missing == 8 && value.is_nan())
                {
                    default_left
                } else {
                    value <= split.threshold
                }
            };
            idx = (if left { split.left } else { split.right }) >> SHIFT;
        }
        self.leaves[(!idx) as usize]
    }
}

impl Model {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() as u64 > LIMIT {
            return None;
        }
        let text = std::str::from_utf8(bytes).ok()?;
        let (ensemble, tail) = text.split_once("end of trees")?;
        let mut sections = ensemble.split("\nTree=");
        let header = fields(sections.next()?);
        let names = *header.get("feature_names")?;
        let width = names.split_whitespace().count();
        if !text.starts_with("tree")
            || header.get("version") != Some(&"v4")
            || header.get("num_class") != Some(&"1")
            || header.get("objective")?.split_whitespace().next() != Some("regression")
            || !(1..=32).contains(&width)
            || header
                .get("num_tree_per_iteration")
                .is_some_and(|v| *v != "1")
            || header
                .get("max_feature_idx")
                .is_some_and(|x| x.parse::<usize>().ok() != Some(width - 1))
            || !names
                .split_whitespace()
                .take(32)
                .eq(FEATURES.split_whitespace().take(width))
        {
            return None;
        }
        let mut trees = Vec::new();
        for section in sections {
            if trees.len() >= 4096 || section.lines().next()?.parse::<usize>().ok()? != trees.len()
            {
                return None;
            }
            trees.push(Tree::parse(section, width)?);
        }
        if trees.is_empty() || header.get("tree_sizes")?.split_whitespace().count() != trees.len() {
            return None;
        }
        let mut scales = Vec::new();
        if let Some((_, block)) = tail.split_once("[transforms]") {
            let f = fields(block.split_once("[/transforms]")?.0);
            if !matches!(f.get("transform"), Some(&"true" | &"false")) {
                return None;
            }
            if f.get("transform") == Some(&"true") {
                for (i, name) in FEATURES.split_whitespace().enumerate() {
                    if let Some(ordered) = f.get(i.to_string().as_str())
                        && *ordered != name
                    {
                        return None;
                    }
                }
                let mut seen = [false; 32];
                for (key, kind) in &f {
                    let Some(id) = key.strip_suffix("_type") else {
                        continue;
                    };
                    let center = match *kind {
                        "StandardScaler" => "mean",
                        "RobustScaler" => "center",
                        _ => return None,
                    };
                    let slots = numbers::<usize>(f.get(format!("{id}_features").as_str())?)?;
                    let centers = numbers::<f64>(f.get(format!("{id}_{center}").as_str())?)?;
                    let scale = numbers::<f64>(f.get(format!("{id}_scale").as_str())?)?;
                    if slots.len() != centers.len() || slots.len() != scale.len() {
                        return None;
                    }
                    for ((slot, offset), divisor) in slots.into_iter().zip(centers).zip(scale) {
                        if slot >= width
                            || *seen.get(slot)?
                            || !offset.is_finite()
                            || !divisor.is_finite()
                            || divisor <= 0.0
                        {
                            return None;
                        }
                        *seen.get_mut(slot)? = true;
                        scales.push((slot, offset, divisor));
                    }
                }
                if scales.is_empty() {
                    return None;
                }
            }
        }
        let coef = if ensemble
            .lines()
            .take_while(|l| !l.starts_with("Tree="))
            .any(|l| l.trim() == "average_output")
        {
            1. / trees.len() as f64
        } else {
            1.
        };
        Some(Self {
            trees,
            scales,
            coef,
        })
    }
    pub fn normalize(&self, mut features: Features) -> Features {
        for &(i, offset, divisor) in &self.scales {
            if let Some(x) = features.get_mut(i) {
                *x = (*x - offset) / divisor;
            }
        }
        features
    }
    pub fn predict(&self, features: Features) -> Option<f64> {
        let score = self.raw_predict(features);
        (score.is_finite() && score > 0.).then_some(score)
    }
    pub fn raw_predict(&self, features: Features) -> f64 {
        let features = self.normalize(features);
        self.trees
            .iter()
            .map(|tree| tree.predict(&features) * self.coef)
            .sum::<f64>()
    }
}

#[cfg(test)]
pub(super) const TEST_TREE: &str = "tree\nversion=v4\nnum_class=1\nobjective=regression\nfeature_names=success failure\ntree_sizes=1\nTree=0\nnum_leaves=3\nsplit_feature=0 1\nthreshold=1 0\ndecision_type=2 9\nleft_child=-1 -2\nright_child=1 -3\ncat_boundaries=0 1\ncat_threshold=4\nleaf_value=1 2 3\nend of trees\n[transforms]\nstd_type=StandardScaler\nstd_features=0\nstd_mean=3\nstd_scale=2\ntransform=true\n[/transforms]";
#[cfg(test)]
mod tests {
    use super::TEST_TREE as TREE;
    use super::*;
    #[test]
    fn evaluates_scaled_threshold_and_categorical_split() {
        let model = Model::parse(TREE.as_bytes()).unwrap();
        let mut f = [0.; 32];
        f[0] = 5.;
        assert_eq!(model.predict(f), Some(1.));
        f[0] = 6.;
        f[1] = 2.;
        assert_eq!(model.predict(f), Some(2.));
        f[1] = 3.;
        assert_eq!(model.predict(f), Some(3.));
    }
    #[test]
    fn rejects_invalid_models() {
        for bad in [
            "html".to_string(),
            TREE.replace("-1 -2", "0 -2"),
            TREE.replace("std_scale=2", "std_scale=0"),
            TREE.replace("success failure", &format!("{FEATURES} unsupported")),
            TREE.replace("transform=true", "transform=invalid"),
            TREE.replace("std_features=0", "std_features=2"),
            TREE.replace("decision_type=2 9", "decision_type=16 9"),
            TREE.replace("0 1", "0 99"),
            TREE.replace("end of trees", ""),
        ] {
            assert!(Model::parse(bad.as_bytes()).is_none());
        }
    }
}
