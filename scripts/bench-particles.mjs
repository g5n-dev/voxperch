// Run with Node 24+ from the repo. An optional second source tree enables a paired comparison.
// This measures the CPU simulation only. No renderer or screen refresh is part of the timing.
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

export async function load(root) {
  const module = (name) => import(pathToFileURL(resolve(root, "src/effects/" + name + ".ts")).href);
  return { ...(await module("field")), ...(await module("water")) };
}

export function scenario(lib, interactive, width = 1040, height = 481) {
  const field = new lib.ParticleField();
  const style = lib.defaultWater;
  const points = new Float32Array(50000 * 4);
  if (interactive) field.setPhase("listening");
  return function project(i) {
    if (interactive) {
      const x = 0.5 + Math.sin(i * 0.06) * 0.37;
      const y = 0.5 + Math.cos(i * 0.037) * 0.34;
      field.hover(x, y, true);
      if (i % 5 === 0) field.pulse(x, y, 0.55);
    }
    field.advance(1 / 30, style, interactive ? 0.1 * (1 + Math.sin(i * 0.35)) : 0);
    const count = field.project(points, style, width, height, 2);
    field.affect(points, count, width, height);
    return points.subarray(0, count * 4);
  };
}
export function measure(lib, interactive, frames = 100) {
  const render = scenario(lib, interactive);
  for (let i = 0; i < 30; i++) render(i);
  const t = performance.now();
  let check = 0;
  for (let i = 30; i < frames + 30; i++) check += render(i).at(-2);
  const ms = (performance.now() - t) / frames;
  if (!Number.isFinite(check) || check <= 0) throw Error("Invalid output");
  return ms;
}
export function compare(a, b, active, width, height) {
  const first = scenario(a, active, width, height);
  const second = scenario(b, active, width, height);
  let maxError = 0;
  for (let i = 0; i < 90; i++) {
    const x = first(i),
      y = second(i);
    if (x.length !== y.length) throw Error("Particle count changed");
    for (let k = 0; k < x.length; k++) maxError = Math.max(maxError, Math.abs(x[k] - y[k]));
  }
  if (!(maxError < 0.00001)) throw Error("Projection changed by " + maxError);
  return maxError;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const roots = process.argv[2] ? [process.argv[2], "."] : ["."];
  const libs = await Promise.all(roots.map(load));
  for (const active of [false, true]) {
    const name = active ? "drag with audio and ripples" : "idle";
    if (libs.length === 2) {
      for (const [w, h] of [
        [1040, 481],
        [390, 572],
      ]) {
        console.log(name, w, h, "max component error", compare(...libs, active, w, h));
      }
    }
    const results = libs.map(() => []);
    for (let round = 0; round < 7; round++) {
      const order = [...libs.keys()];
      if (round % 2) order.reverse();
      for (const i of order) results[i].push(measure(libs[i], active));
    }
    for (const i of results.keys()) {
      const data = results[i].sort((a, b) => a - b);
      console.log(
        name,
        roots[i],
        "median ms/frame",
        data[3].toFixed(4),
        "range",
        data[0].toFixed(4),
        data[6].toFixed(4),
      );
    }
  }
}
