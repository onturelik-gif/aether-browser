import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { copyFileSync, existsSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { preview } from "vite";

// The desktop shortcut uses the compiled frame, not the HMR server.
// Include new and deleted inputs, but ignore generated output and fixtures.
const inputs = execFileSync(
  "git",
  ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "."],
  { encoding: "utf8" },
)
  .split("\0")
  .filter((file) => file && !file.includes("/tests/") && !file.startsWith("dist/"));
const stamp = "../target/aether-dev-frame.json";
const signature = JSON.stringify(
  [...inputs, "../pnpm-lock.yaml"].map((file) => {
    const info = statSync(file, { throwIfNoEntry: false });
    return [file, info?.mtimeMs, info?.size];
  }),
);
const pages = ["browser", "panel", "mini", "onboarding"];
if (
  !existsSync(stamp) ||
  readFileSync(stamp, "utf8") !== signature ||
  pages.some((name) => !existsSync("dist/" + name + ".html"))
) {
  execFileSync("cmd.exe", ["/d", "/c", "pnpm run build"], { stdio: "inherit" });
}

const env = {
  ...process.env,
  TAURI_CONFIG: readFileSync("../desktop/tauri.dev.conf.json", "utf8"),
};
execFileSync("cargo", ["build", "--locked", "-p", "zephium-desktop", "--bin", "zephium-desktop"], {
  cwd: "..",
  env,
  stdio: "inherit",
});
writeFileSync(stamp, signature);
const binary = resolve("../target/debug/zephium-desktop.exe");
const app = resolve("../target/debug/aether-dev.exe");
const server = await preview({ preview: { host: "127.0.0.1", port: 1420, strictPort: true } });
try {
  if (!existsSync(app) || statSync(binary).mtimeMs !== statSync(app).mtimeMs) {
    copyFileSync(binary, app);
  }
  const child = spawn(app, [], { cwd: "../desktop", stdio: "inherit" });
  const [code] = await once(child, "exit");
  process.exitCode = code ?? 1;
} finally {
  await server.close();
}
