// Version comparison shared by the Rust side (update check) and the
// page (What's New dialog). Its Rust twin is src-tauri/crates/core/src/version.rs.

/**
 * Compare dotted version strings numerically ('1.10.0' > '1.2.0'). Returns
 * -1 | 0 | 1. A leading "v" is ignored. A prerelease ('1.0.0-beta.1') sorts
 * below its release ('1.0.0'); two prereleases of the same release compare
 * equal — the app never ships prerelease tags, this only keeps a stray one
 * from being mistaken for an upgrade.
 */
export function compareVersions(a, b) {
  const pa = parse(a);
  const pb = parse(b);
  for (let i = 0; i < Math.max(pa.nums.length, pb.nums.length); i++) {
    const d = (pa.nums[i] ?? 0) - (pb.nums[i] ?? 0);
    if (d) return d < 0 ? -1 : 1;
  }
  if (pa.prerelease !== pb.prerelease) return pa.prerelease ? -1 : 1;
  return 0;
}

function parse(v) {
  const s = String(v ?? '').trim().replace(/^v/i, '');
  const dash = s.indexOf('-');
  const core = dash === -1 ? s : s.slice(0, dash);
  return {
    nums: core.split('.').map((n) => parseInt(n, 10) || 0),
    prerelease: dash !== -1,
  };
}
