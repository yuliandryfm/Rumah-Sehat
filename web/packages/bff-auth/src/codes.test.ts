// Setiap kode respons yang dipancarkan BFF terdaftar di docs/05-response-codes.md dengan HTTP dan deskripsi
// yang sama (coding-standards §3.5; registry §5 butir 3–4).

import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import { BFF_CODES } from "./http.ts";
import { REPO_ROOT } from "./testing/containers.ts";

function registry(): Map<string, { http: number[]; message: string }> {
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

describe("kode respons BFF", () => {
  const reg = registry();

  test.each(Object.entries(BFF_CODES))("%s terdaftar dengan HTTP dan pesan sama", (_n, c) => {
    const baris = reg.get(c.rc);
    expect(baris?.message).toBe(c.message);
    // Kode sukses berlaku untuk 200/201/202; kode galat tepat satu status.
    expect(baris?.http).toEqual(c.rc === "0000" ? [200, 201, 202] : [c.http]);
    expect(baris?.http).toContain(c.http);
    expect(c.rc === "0000").toBe(c.http < 300);
  });
});
