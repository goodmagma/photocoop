// Windows only: puts in src-tauri/binaries/helper the program that runs the model of the search
// (crates/photocoop-search) with the libraries it needs, which the installer copies next to the
// app (bundle.resources in src-tauri/tauri.windows.conf.json). Not every computer has them:
// - the C++ libraries of Microsoft, from the folder of Visual Studio for programs to ship;
// - DirectML, for the graphics card, from the build of `ort`.

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

if (process.platform !== "win32") {
  console.log("The program of the model is for Windows only.");
  process.exit(0);
}

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const out = join(root, "src-tauri", "binaries", "helper");
const read = (command, args) =>
  execFileSync(command, args, { cwd: root, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 });

/** The newest folder with the 64-bit C++ libraries. */
function libraries() {
  const vswhere = join(process.env["ProgramFiles(x86)"], "Microsoft Visual Studio", "Installer", "vswhere.exe");
  const version = (path) => path.match(/\\MSVC\\([\d.]+)\\x64\\/i)?.[1].split(".").map(Number);
  const newer = (a, b) => version(b).map((n, i) => n - version(a)[i]).find((d) => d !== 0) ?? 0;
  const pattern = "VC\\Redist\\MSVC\\**\\x64\\Microsoft.VC*.CRT\\msvcp140.dll";
  const found = read(vswhere, ["-all", "-products", "*", "-find", pattern])
    .split(/\r?\n/)
    .filter(version)
    .sort(newer);
  if (!found.length) throw new Error("the C++ libraries of Visual Studio were not found");
  return dirname(found[0]);
}

execFileSync("cargo", ["build", "--release", "-p", "photocoop-search", "--bin", "photocoop-search"], {
  cwd: root,
  stdio: "inherit",
});
const built = join(JSON.parse(read("cargo", ["metadata", "--no-deps", "--format-version", "1"])).target_directory, "release");

const ship = new Map();
/** Adds a file, and the C++ libraries it names. */
function add(path, crt) {
  const name = basename(path).toLowerCase();
  if (ship.has(name)) return;
  const bytes = readFileSync(path);
  ship.set(name, bytes);
  for (const [library] of bytes.toString("latin1").matchAll(/(msvcp|vcruntime|concrt|vccorlib)140\w*\.dll/gi)) {
    add(join(crt, library.toLowerCase()), crt);
  }
}
const crt = libraries();
add(join(built, "photocoop-search.exe"), crt);
add(join(built, "DirectML.dll"), crt);

mkdirSync(out, { recursive: true });
for (const old of readdirSync(out)) if (!ship.has(old)) rmSync(join(out, old));
for (const [name, bytes] of ship) {
  const path = join(out, name);
  // A file that is the same is left as it is, so that the app is not built again.
  if (!existsSync(path) || !readFileSync(path).equals(bytes)) writeFileSync(path, bytes);
  console.log(`helper/${name}: ${(bytes.length / 1e6).toFixed(1)} MB`);
}
