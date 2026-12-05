use super::types::{ContentKind, Family, Integrity, Route};
use reqwest::Url;

const BMCL: &str = "bmclapi2.bangbang93.com";

/// Constructs candidates without granting delegation to user-provided URLs.
pub(crate) fn candidates(original: &str, family: Family, integrity: &Integrity) -> crate::Result<Vec<Route>> {
	if integrity.sha1.is_some() && !integrity.trusted() {
		return Err(crate::ErrorKind::InputError("Minecraft download has an invalid expected SHA-1".into()).into());
	}
	let mut url = Url::parse(original).map_err(|error| {
		crate::ErrorKind::InputError(format!("Invalid Minecraft download URL: {error}"))
	})?;
	let userinfo = original.split_once("://").is_some_and(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default().contains('@'));
	if userinfo || !url.username().is_empty() || url.password().is_some() {
		return Err(crate::ErrorKind::InputError("Minecraft download URLs must not contain credentials".into()).into());
	}
	if url.host_str().is_none() || !matches!(url.scheme(), "http" | "https") {
		return Err(crate::ErrorKind::InputError("Minecraft downloads require an HTTP(S) host".into()).into());
	}
	if url.scheme() == "http" && url.host_str() == Some("resources.download.minecraft.net") {
		url.set_scheme("https").map_err(|_| crate::ErrorKind::InputError("Cannot upgrade resource URL".into()))?;
	}
	url.set_fragment(None);
	let mut routes = vec![Route { url: url.clone(), mirror: false, delegate: false }];
	let validated_metadata = integrity.kind == ContentKind::Json && matches!(family, Family::Metadata | Family::Loader)
		&& matches!((url.host_str().unwrap_or_default(), url.path()),
			("piston-meta.mojang.com" | "launchermeta.mojang.com", "/mc/game/version_manifest_v2.json" | "/mc/game/version_manifest.json"))
		|| integrity.kind == ContentKind::Json && family == Family::Loader
			&& url.host_str() == Some("meta.fabricmc.net") && url.path().starts_with("/v2/");
	if (!integrity.trusted() && !validated_metadata) || url.scheme() != "https"
		|| url.port_or_known_default() != Some(443) || url.query().is_some() || family == Family::Java {
		return Ok(routes);
	}
	let path = url.path();
	let mapped = match url.host_str().unwrap_or_default() {
		"piston-data.mojang.com" | "launcher.mojang.com" | "piston-meta.mojang.com" | "launchermeta.mojang.com"
			if path.starts_with("/v1/objects/") || path.starts_with("/v1/packages/") || path.starts_with("/mc/game/") => Some((BMCL, path.to_string())),
		"resources.download.minecraft.net" => Some((BMCL, format!("/assets{path}"))),
		"libraries.minecraft.net" | "maven.minecraftforge.net" | "maven.fabricmc.net" => Some((BMCL, format!("/maven{path}"))),
		"files.minecraftforge.net" => path.strip_prefix("/maven/").map(|suffix| (BMCL, format!("/maven/{suffix}"))),
		"maven.neoforged.net" => path.strip_prefix("/releases/").map(|suffix| (BMCL, format!("/maven/{suffix}"))),
		"meta.fabricmc.net" if path.starts_with("/v2/") => Some((BMCL, format!("/fabric-meta{path}"))),
		"repo1.maven.org" | "repo.maven.apache.org" => path.strip_prefix("/maven2/").map(|suffix| ("maven.aliyun.com", format!("/repository/central/{suffix}"))),
		_ => None,
	};
	if let Some((host, path)) = mapped {
		let mut mirror = url;
		mirror.set_host(Some(host)).map_err(|error| crate::ErrorKind::InputError(format!("Invalid mirror host: {error}")))?;
		mirror.set_path(&path);
		routes.push(Route { url: mirror, mirror: true, delegate: host == BMCL });
	}
	Ok(routes)
}

#[cfg(test)]
mod tests {
	use super::*;
	use super::super::types::ContentKind;

	fn trusted() -> Integrity {
		Integrity { sha1: Some("a".repeat(40)), size: None, kind: ContentKind::Binary }
	}

	#[test]
	fn maps_by_host_and_path_not_family() {
		let routes = candidates("https://piston-data.mojang.com/v1/objects/hash/client.jar#ignored", Family::Library, &trusted()).unwrap();
		assert_eq!(routes[1].url.as_str(), "https://bmclapi2.bangbang93.com/v1/objects/hash/client.jar");
		assert!(routes[1].delegate);
		let assets = candidates("http://resources.download.minecraft.net/ab/hash", Family::Asset, &trusted()).unwrap();
		assert_eq!(assets[0].url.scheme(), "https");
		assert_eq!(assets[1].url.path(), "/assets/ab/hash");
	}

	#[test]
	fn preserves_raw_metadata_and_maven_encoding() {
		let routes = candidates("https://launchermeta.mojang.com/v1/packages/hash/1.0.json", Family::Metadata, &trusted()).unwrap();
		assert_eq!(routes[1].url.path(), "/v1/packages/hash/1.0.json");
		let routes = candidates("https://repo.maven.apache.org/maven2/a%20b/file.jar", Family::Loader, &trusted()).unwrap();
		assert_eq!(routes[1].url.as_str(), "https://maven.aliyun.com/repository/central/a%20b/file.jar");
		assert!(!routes[1].delegate);
	}

	#[test]
	fn loader_maven_paths_are_not_confused_with_official_libraries() {
		for (original, expected) in [
			("https://libraries.minecraft.net/a/b.jar", "/maven/a/b.jar"),
			("https://maven.minecraftforge.net/a/b.jar", "/maven/a/b.jar"),
			("https://files.minecraftforge.net/maven/a/b.jar", "/maven/a/b.jar"),
			("https://maven.fabricmc.net/a/b.jar", "/maven/a/b.jar"),
			("https://maven.neoforged.net/releases/a/b.jar", "/maven/a/b.jar"),
			("https://meta.fabricmc.net/v2/versions/loader", "/fabric-meta/v2/versions/loader"),
		] {
			let routes = candidates(original, Family::Loader, &trusted()).unwrap();
			assert_eq!(routes[1].url.path(), expected);
			assert!(routes[1].delegate);
		}
		assert_eq!(candidates("https://maven.neoforged.net/api/maven/versions/releases/a", Family::Metadata, &trusted()).unwrap().len(), 1);
	}

	#[test]
	fn anonymous_metadata_is_limited_to_equivalent_protocols() {
		let json = Integrity { sha1: None, size: None, kind: ContentKind::Json };
		assert_eq!(candidates("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json", Family::Metadata, &json).unwrap().len(), 2);
		assert_eq!(candidates("https://meta.fabricmc.net/v2/versions/loader", Family::Loader, &json).unwrap().len(), 2);
		assert_eq!(candidates("https://metadata.example.net/minecraft/v0/manifest.json", Family::Metadata, &json).unwrap().len(), 1);
		assert_eq!(candidates("https://piston-meta.mojang.com/v1/packages/hash/version.json", Family::Metadata, &json).unwrap().len(), 1);
	}

	#[test]
	fn signed_queries_and_java_never_gain_mirror_candidates() {
		assert_eq!(candidates("https://libraries.minecraft.net/a.jar?signature=private", Family::Library, &trusted()).unwrap().len(), 1);
		assert_eq!(candidates("https://cdn.azul.com/zulu/bin/archive.zip", Family::Java, &trusted()).unwrap().len(), 1);
	}

	#[test]
	fn refuses_implicit_trust_and_lookalike_hosts() {
		let untrusted = Integrity { sha1: None, size: None, kind: ContentKind::Json };
		assert_eq!(candidates("https://libraries.minecraft.net/a.jar", Family::Library, &untrusted).unwrap().len(), 1);
		for url in ["https://libraries.minecraft.net.evil.test/a.jar", "https://bmclapi2.bangbang93.com/a.jar", "https://libraries.minecraft.net:8443/a.jar"] {
			let routes = candidates(url, Family::Library, &trusted()).unwrap();
			assert_eq!(routes.len(), 1);
			assert!(!routes[0].delegate);
		}
		assert!(candidates("https://user:secret@libraries.minecraft.net/a.jar", Family::Library, &trusted()).is_err());
		assert!(candidates("https://@libraries.minecraft.net/a.jar", Family::Library, &trusted()).is_err());
	}
}
