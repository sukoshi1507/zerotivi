//! HLS master playlists: choosing the variant worth decoding on this device. The CardputerZero decodes a 1080p stream
//! at a third of real time (measured), and its screens are 320 pixels wide, so the biggest picture is never the answer.

/// Value of `KEY=` in an `#EXT-X-STREAM-INF` attribute list (quoted or not).
fn attr<'a>(attrs: &'a str, key: &str) -> Option<&'a str> {
    let mut rest = attrs;
    while let Some(pos) = rest.find(key) {
        let before_ok = pos == 0 || rest[..pos].ends_with(',');
        let after = &rest[pos + key.len()..];
        if before_ok && after.starts_with('=') {
            let v = &after[1..];
            return Some(if let Some(q) = v.strip_prefix('"') {
                q.split('"').next().unwrap_or("")
            } else {
                v.split(',').next().unwrap_or("")
            });
        }
        rest = after;
    }
    None
}

fn height(attrs: &str) -> Option<u32> {
    attr(attrs, "RESOLUTION")?.split(['x', 'X']).nth(1)?.parse().ok()
}

/// The address `uri` found in a playlist fetched from `base`.
pub fn resolve(base: &str, uri: &str) -> String {
    if uri.starts_with("http://") || uri.starts_with("https://") {
        return uri.to_string();
    }
    let no_query = base.split(['?', '#']).next().unwrap_or(base);
    if let Some(path) = uri.strip_prefix('/') {
        let scheme_end = no_query.find("://").map_or(0, |i| i + 3);
        let origin_end = no_query[scheme_end..].find('/').map_or(no_query.len(), |i| scheme_end + i);
        return format!("{}/{path}", &no_query[..origin_end]);
    }
    let dir_end = no_query.rfind('/').map_or(0, |i| i + 1);
    format!("{}{uri}", &no_query[..dir_end])
}

/// The variant of a master playlist to play: the highest bandwidth among those at most `max_height` lines tall (a variant
/// without a size counts as fitting), else the lowest bandwidth there is. `None` when the text is not a master playlist
/// (a media playlist is played as it is).
pub fn pick_variant(master: &str, base: &str, max_height: u32) -> Option<String> {
    let mut variants: Vec<(u64, Option<u32>, String)> = Vec::new();
    let mut lines = master.lines().map(str::trim);
    while let Some(line) = lines.next() {
        let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") else { continue };
        let uri = lines.by_ref().find(|l| !l.is_empty() && !l.starts_with('#'))?;
        let bandwidth = attr(attrs, "BANDWIDTH").and_then(|b| b.parse().ok()).unwrap_or(0);
        variants.push((bandwidth, height(attrs), resolve(base, uri)));
    }
    let fits = |v: &&(u64, Option<u32>, String)| v.1.is_none_or(|h| h <= max_height);
    let best = variants.iter().filter(fits).max_by_key(|v| v.0).or_else(|| variants.iter().min_by_key(|v| v.0))?;
    Some(best.2.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRANCE3: &str = "#EXTM3U
#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=5192000,CODECS=\"avc1.640020,mp4a.40.2\",RESOLUTION=1280x720
https://n.example/p.m3u8?bitrate=5192000
#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=8192000,CODECS=\"avc1.64002a,mp4a.40.2\",RESOLUTION=1920x1080
https://n.example/p.m3u8?bitrate=8192000
#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=692000,CODECS=\"avc1.64001e,mp4a.40.2\",RESOLUTION=640x360
https://n.example/p.m3u8?bitrate=692000
#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=1192000,CODECS=\"avc1.64001f,mp4a.40.2\",RESOLUTION=960x540
https://n.example/p.m3u8?bitrate=1192000
";

    #[test]
    fn the_biggest_variant_that_is_not_too_tall_is_chosen() {
        assert_eq!(pick_variant(FRANCE3, "https://x/m.m3u8", 360).as_deref(), Some("https://n.example/p.m3u8?bitrate=692000"));
        assert_eq!(pick_variant(FRANCE3, "https://x/m.m3u8", 540).as_deref(), Some("https://n.example/p.m3u8?bitrate=1192000"));
    }

    #[test]
    fn when_all_are_too_tall_the_lowest_bandwidth_wins() {
        assert_eq!(pick_variant(FRANCE3, "https://x/m.m3u8", 200).as_deref(), Some("https://n.example/p.m3u8?bitrate=692000"));
    }

    #[test]
    fn relative_addresses_follow_the_playlist_and_a_media_playlist_is_left_alone() {
        let m = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=450594,RESOLUTION=428x240,FRAME-RATE=25.000\nlow.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=718775,RESOLUTION=854x480\n/abs/mid.m3u8\n";
        assert_eq!(
            pick_variant(m, "https://cdn.example/live/eds/index.m3u8?x=1", 480).as_deref(),
            Some("https://cdn.example/abs/mid.m3u8")
        );
        assert_eq!(
            pick_variant(m, "https://cdn.example/live/eds/index.m3u8", 300).as_deref(),
            Some("https://cdn.example/live/eds/low.m3u8")
        );
        assert_eq!(pick_variant("#EXTM3U\n#EXTINF:6,\nseg1.ts\n", "https://x/a.m3u8", 360), None);
        assert_eq!(pick_variant("", "https://x/a.m3u8", 360), None);
    }

    #[test]
    fn a_variant_without_a_size_counts_as_fitting() {
        let m = "#EXT-X-STREAM-INF:BANDWIDTH=300\na.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=900,RESOLUTION=1920x1080\nb.m3u8\n";
        assert_eq!(pick_variant(m, "https://h/z.m3u8", 360).as_deref(), Some("https://h/a.m3u8"));
    }
}
