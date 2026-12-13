//! Deterministic, alpha-weighted OKLab clustering for local background thumbnails.
use image::DynamicImage;
use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 1;
const CLUSTERS: usize = 10;
const SWATCHES: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Color {
	hex: String,
	hue: u16,
}

#[derive(Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Palette {
	colors: Vec<Color>,
	smart: Option<Color>,
	dominant: Option<Color>,
	vibrant: Option<Color>,
}

impl Palette {
	pub fn valid(&self) -> bool {
		self.colors.len() <= SWATCHES && self.colors.iter().all(|color| {
			color.hue < 360 && color.hex.len() == 7 && color.hex.starts_with('#')
				&& color.hex[1..].bytes().all(|b| b.is_ascii_hexdigit())
		}) && [&self.smart, &self.dominant, &self.vibrant].into_iter().all(|choice| match choice {
			Some(color) => self.colors.contains(color),
			None => self.colors.is_empty(),
		})
	}
}

type Lab = [f64; 3];

fn oklab([r, g, b]: [u8; 3]) -> Lab {
	let [r, g, b] = [r, g, b].map(|value| {
		let v = f64::from(value) / 255.;
		if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
	});
	let l = (0.4122214708*r + 0.5363325363*g + 0.0514459929*b).cbrt();
	let m = (0.2119034982*r + 0.6806995451*g + 0.1073969566*b).cbrt();
	let s = (0.0883024619*r + 0.2817188376*g + 0.6299787005*b).cbrt();
	[
		0.2104542553*l + 0.7936177850*m - 0.0040720468*s,
		1.9779984951*l - 2.4285922050*m + 0.4505937099*s,
		0.0259040371*l + 0.7827717662*m - 0.8086757660*s,
	]
}

fn swatch([l, a, b]: Lab) -> Option<Color> {
	if a.hypot(b) < 0.025 { return None; }
	let x = (l + 0.3963377774*a + 0.2158037573*b).powi(3);
	let y = (l - 0.1055613458*a - 0.0638541728*b).powi(3);
	let z = (l - 0.0894841775*a - 1.2914855480*b).powi(3);
	let [r, g, b] = [
		4.0767416621*x - 3.3077115913*y + 0.2309699292*z,
		-1.2684380046*x + 2.6097574011*y - 0.3413193965*z,
		-0.0041960863*x - 0.7034186147*y + 1.7076147010*z,
	].map(|v| {
		let srgb = if v <= 0.0031308 { 12.92*v } else { 1.055*v.powf(1./2.4) - 0.055 };
		(srgb.clamp(0., 1.) * 255.).round() as u8
	});
	let hex = format!("#{r:02X}{g:02X}{b:02X}");
	let [r, g, b] = [r, g, b].map(f64::from);
	let max = r.max(g).max(b);
	let delta = max - r.min(g).min(b);
	if delta < 5. { return None; }
	let sector = if max == r { (g-b)/delta } else if max == g { 2. + (b-r)/delta } else { 4. + (r-g)/delta };
	let hue = (sector * 60.).round().rem_euclid(360.) as u16;
	Some(Color { hex, hue })
}

struct Sample {
	lab: Lab,
	weight: f64,
	centrality: f64,
}

#[derive(Clone, Default)]
struct Cluster {
	sum: Lab,
	weight: f64,
	centrality: f64,
}

impl Cluster {
	fn add(&mut self, sample: &Sample) {
		self.weight += sample.weight;
		self.centrality += sample.centrality * sample.weight;
		for (sum, value) in self.sum.iter_mut().zip(sample.lab) { *sum += value * sample.weight; }
	}

	fn mean(&self) -> Lab { self.sum.map(|sum| sum / self.weight) }
}

fn distance(a: Lab, b: Lab) -> f64 {
	(a[0]-b[0]).powi(2) + (a[1]-b[1]).powi(2) + (a[2]-b[2]).powi(2)
}

fn cluster(samples: &[Sample], first: Lab) -> Vec<Cluster> {
	let mut centers = vec![first];
	let mut nearest = vec![f64::INFINITY; samples.len()];
	while centers.len() < CLUSTERS {
		let mut best = 0.;
		let mut next = None;
		for (sample, d) in samples.iter().zip(&mut nearest) {
			*d = d.min(distance(sample.lab, *centers.last().unwrap()));
			let score = *d * sample.weight;
			if score > best { best = score; next = Some(sample.lab); }
		}
		if best < 0.0001 { break; }
		centers.push(next.unwrap());
	}
	let mut groups = vec![Cluster::default(); centers.len()];
	for _ in 0..12 {
		groups.fill(Cluster::default());
		for sample in samples {
			let mut best = (0, f64::INFINITY);
			for (i, &center) in centers.iter().enumerate() {
				let d = distance(sample.lab, center);
				if d < best.1 { best = (i, d); }
			}
			groups[best.0].add(sample);
		}
		let mut moved = false;
		for (center, group) in centers.iter_mut().zip(&groups) {
			if group.weight == 0. { continue; }
			let mean = group.mean();
			moved |= distance(*center, mean) > 1e-7;
			*center = mean;
		}
		if !moved { break; }
	}
	groups
}

struct Candidate {
	color: Color,
	share: f64,
	chroma: f64,
	tone: f64,
	centrality: f64,
	smart: f64,
}

fn hue_distance(a: u16, b: u16) -> u16 {
	let diff = a.abs_diff(b);
	diff.min(360 - diff)
}

pub fn extract(thumbnail: &DynamicImage) -> Palette {
	let image = thumbnail.resize(160, 160, image::imageops::FilterType::Nearest).to_rgba8();
	let mut samples = Vec::with_capacity(image.len() / 4);
	let mut all = Cluster::default();
	for (x, y, pixel) in image.enumerate_pixels() {
		let [r, g, b, alpha] = pixel.0;
		if alpha == 0 { continue; }
		let lab = oklab([r, g, b]);
		let dx = (2.*f64::from(x) + 1.) / f64::from(image.width()) - 1.;
		let dy = (2.*f64::from(y) + 1.) / f64::from(image.height()) - 1.;
		let sample = Sample {
			lab,
			weight: f64::from(alpha) / 255.,
			centrality: (1. - dx*dx - dy*dy).max(0.),
		};
		all.add(&sample);
		samples.push(sample);
	}
	if all.weight == 0. { return Palette::default(); }
	let mut candidates: Vec<_> = cluster(&samples, all.mean()).into_iter().filter_map(|group| {
		let share = group.weight / all.weight;
		if share < 0.005 { return None; }
		let [l, a, b] = group.mean();
		Some(Candidate {
			color: swatch([l, a, b])?, share,
			chroma: (a.hypot(b) / 0.28).min(1.),
			tone: (1. - (l - 0.62).abs() / 0.5).max(0.),
			centrality: group.centrality / group.weight,
			smart: 0.,
		})
	}).collect();
	if candidates.is_empty() { return Palette::default(); }
	let neighborhood: Vec<f64> = candidates.iter().map(|item| {
		candidates.iter().filter(|other| hue_distance(item.color.hue, other.color.hue) <= 18)
			.map(|other| other.share).sum()
	}).collect();
	for (item, nearby) in candidates.iter_mut().zip(neighborhood) {
		item.smart = 0.40*nearby + 0.30*item.chroma + 0.15*item.tone + 0.10*item.share + 0.05*item.centrality;
	}
	candidates.sort_by(|a, b| b.smart.total_cmp(&a.smart));
	let best = |score: fn(&Candidate) -> f64| {
		candidates.iter().max_by(|a, b| score(a).total_cmp(&score(b))).map(|item| item.color.clone())
	};
	let mut palette = Palette {
		smart: Some(candidates[0].color.clone()),
		dominant: best(|item| item.share),
		vibrant: best(|item| 0.75*item.chroma + 0.15*item.tone + 0.10*item.share.sqrt()),
		colors: Vec::new(),
	};
	for color in [&palette.smart, &palette.dominant, &palette.vibrant].into_iter().flatten() {
		if !palette.colors.contains(color) { palette.colors.push(color.clone()); }
	}
	for item in candidates {
		if palette.colors.len() == SWATCHES { break; }
		if palette.colors.iter().all(|other| hue_distance(item.color.hue, other.hue) >= 10) {
			palette.colors.push(item.color);
		}
	}
	palette
}

#[cfg(test)]
mod tests {
	use super::*;
	use image::{Rgba, RgbaImage};

	#[test]
	fn neutral_or_invisible_pixels_do_not_create_a_hue() {
		for pixel in [[128,128,128,255], [255,0,0,0], [0,0,0,255], [255,255,255,255]] {
			let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(12, 8, Rgba(pixel)));
			assert_eq!(extract(&image), Palette::default());
		}
	}

	#[test]
	fn alpha_weights_and_circular_hue_distance_affect_color_selection() {
		let image = DynamicImage::ImageRgba8(RgbaImage::from_fn(160, 80, |x, _| {
			Rgba(if x < 120 { [255, 0, 0, 16] } else { [0, 0, 255, 255] })
		}));
		assert_eq!(extract(&image).dominant.unwrap().hue, 240);
		assert_eq!(hue_distance(359, 1), 2);
		assert_eq!(hue_distance(1, 359), 2);
	}

	#[test]
	fn distinguishes_dominant_and_vibrant_and_preserves_red_zero() {
		let image = DynamicImage::ImageRgba8(RgbaImage::from_fn(160, 80, |x, _| {
			Rgba(if x < 120 { [100,140,180,255] } else { [255,0,0,255] })
		}));
		let palette = extract(&image);
		assert!(palette.valid());
		assert_eq!(palette, extract(&image));
		assert_eq!(palette.dominant.unwrap().hue, 210);
		assert_eq!(palette.vibrant.unwrap().hue, 0);
	}
}
