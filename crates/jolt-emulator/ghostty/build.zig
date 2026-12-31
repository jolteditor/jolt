//! Only there to fetch what build.zig.zon names. ../build.rs then runs Ghostty's own build in the fetched folder, as only that joins
//! libghostty-vt and the libraries it needs into one.

pub fn build(_: *@import("std").Build) void {}
