// Baris kode respons dari docs/05-response-codes.md, untuk test.

import { readFileSync } from "node:fs";
import { REPO_ROOT } from "./containers.ts";

export function registry(): Map<string, { http: number[]; message: string }> {
  const md = readFileSync(`${REPO_ROOT}docs/05-response-codes.md`, "utf8");
  const out = new Map<string, { http: number[]; message: string }>();
  for (const line of md.split("\n")) {
    const m = /^\|\s*`(\d{4})`\s*\|\s*(\d{3}(?:\/\d{3})*)\s*\|\s*([^|]+?)\s*\|/.exec(line.trim());
    if (m?.[1] !== undefined && m[2] !== undefined && m[3] !== undefined) {
      out.set(m[1], { http: m[2].split("/").map(Number), message: m[3] });
    }
  }
  return out;
}
