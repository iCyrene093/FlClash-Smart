//! LightGBM v4 single-output regression, including categorical bitsets and
//! the StandardScaler/RobustScaler metadata appended by vernesong.
use std::collections::HashMap;
use std::str::FromStr;

pub const LIMIT: u64 = 64 << 20;
pub const FEATURES: &str = "success failure connect_time latency upload_mb history_upload_mb maxuploadrate_kb history_maxuploadrate_kb download_mb history_download_mb maxdownloadrate_kb history_maxdownloadrate_kb duration_minutes history_duration_minutes last_used_seconds is_udp is_tcp loss_rate cumul_loss_rate asn_feature country_feature address_feature port_feature traffic_ratio traffic_density connection_type_feature asn_hash host_hash ip_hash geoip_hash exit_region exit_asn_hash";
pub type Features = [f64; 32];

struct Split {
    feature: usize,
    threshold: f64,
    left: i32,
    right: i32,
    categories: Option<std::ops::Range<usize>>,
}
struct Tree {
    splits: Vec<Split>,
    bits: Vec<u32>,
    leaves: Vec<f64>,
}
pub struct Model {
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
        for i in 0..n {
            // LightGBM assigns later node numbers to children; reject cycles at load time.
            for child in [left[i], right[i]] {
                if child < 0 {
                    leaves.get((!child) as usize)?;
                } else if child as usize <= i || child as usize >= n {
                    return None;
                }
            }
            if feature[i] >= width || !threshold[i].is_finite() {
                return None;
            }
            let categories = if kind[i] & 1 != 0 {
                let k = threshold[i] as usize;
                if k as f64 != threshold[i] || k >= boundaries.len() {
                    return None;
                }
                let range = boundaries[k]..*boundaries.get(k + 1)?;
                bits.get(range.clone())?;
                Some(range)
            } else {
                None
            };
            splits.push(Split {
                feature: feature[i],
                threshold: threshold[i],
                left: left[i],
                right: right[i],
                categories,
            });
        }
        Some(Self {
            splits,
            bits,
            leaves,
        })
    }

    fn predict(&self, features: &Features) -> f64 {
        if self.splits.is_empty() {
            return self.leaves[0];
        }
        let mut idx = 0i32;
        while idx >= 0 {
            let split = &self.splits[idx as usize];
            let value = features[split.feature];
            let left = if let Some(range) = &split.categories {
                let category = value as usize;
                value >= 0.0
                    && self.bits[range.clone()]
                        .get(category / 32)
                        .is_some_and(|word| word & (1 << (category % 32)) != 0)
            } else {
                value <= split.threshold
            };
            idx = if left { split.left } else { split.right };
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
            || !names
                .split_whitespace()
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
            if f.get("transform") == Some(&"true") {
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
                            || seen[slot]
                            || !offset.is_finite()
                            || !divisor.is_finite()
                            || divisor <= 0.0
                        {
                            return None;
                        }
                        seen[slot] = true;
                        scales.push((slot, offset, divisor));
                    }
                }
                if scales.is_empty() {
                    return None;
                }
            }
        }
        Some(Self { trees, scales })
    }
    pub fn predict(&self, mut features: Features) -> Option<f64> {
        for &(i, offset, divisor) in &self.scales {
            features[i] = (features[i] - offset) / divisor;
        }
        let score = self
            .trees
            .iter()
            .map(|tree| tree.predict(&features))
            .sum::<f64>();
        (score.is_finite() && score > 0.0).then_some(score)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TREE: &str = "tree\nversion=v4\nnum_class=1\nobjective=regression\nfeature_names=success failure\ntree_sizes=1\nTree=0\nnum_leaves=3\nsplit_feature=0 1\nthreshold=1 0\ndecision_type=2 9\nleft_child=-1 -2\nright_child=1 -3\ncat_boundaries=0 1\ncat_threshold=4\nleaf_value=1 2 3\nend of trees\n[transforms]\nstd_type=StandardScaler\nstd_features=0\nstd_mean=3\nstd_scale=2\ntransform=true\n[/transforms]";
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
            TREE.replace("0 1", "0 99"),
            TREE.replace("end of trees", ""),
        ] {
            assert!(Model::parse(bad.as_bytes()).is_none());
        }
    }
}
