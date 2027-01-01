#!/usr/bin/env node
// Starts Windyisle in the background and returns to the prompt; it keeps running after this exits.
const { spawn } = require("child_process");
const path = require("path");

if (process.platform !== "win32") {
  console.error("Windyisle only runs on Windows.");
  process.exit(1);
}

const child = spawn(path.join(__dirname, "windyisle.exe"), { detached: true, stdio: "ignore" });
child.on("error", (error) => {
  console.error(`Windyisle could not start: ${error.message}`);
  process.exitCode = 1;
});
child.on("spawn", () => console.log("Windyisle is at the top of your screen. Hover over it to open it; right-click it for settings or to quit."));
child.unref();
