// Builds release/Peekaboo-Setup.exe: the app, the setup program, then both packed into one file.
import { execFileSync } from "node:child_process";
import os from "node:os";
import path from "node:path";

const root = path.resolve(import.meta.dirname, "..");
const installer = path.join(root, "installer");
const target = process.env.CARGO_TARGET_DIR ?? path.join(root, "src-tauri", "target");

// Rust writes source paths into programs. Without this they would show the user name of this PC.
const cargoHome = process.env.CARGO_HOME ?? path.join(os.homedir(), ".cargo");
const remap = [
  [os.homedir(), "/home"],
  [cargoHome, "/cargo"],
  [root, "/peekaboo"],
].map(([from, to]) => `--remap-path-prefix=${from}=${to}`);
const cargoArgs = [
  "--config",
  `target.x86_64-pc-windows-msvc.rustflags=${JSON.stringify(remap)}`,
];

const run = (cwd, program, ...args) => execFileSync(program, args, { cwd, stdio: "inherit" });
const node = (cwd, script, ...args) => run(cwd, process.execPath, path.join(cwd, script), ...args);

node(root, "node_modules/@tauri-apps/cli/tauri.js", "build", "--no-bundle", "--", ...cargoArgs);
node(installer, "node_modules/typescript/bin/tsc", "--noEmit");
node(installer, "node_modules/vite/bin/vite.js", "build");
run(installer, "cargo", "build", "--release", "--manifest-path", "src-tauri/Cargo.toml", ...cargoArgs);
node(
  root,
  "installer/scripts/build-setup.mjs",
  path.join(target, "release", "peekaboo.exe"),
  path.join(root, "release", "Peekaboo-Setup.exe")
);
