// Setiap kode respons yang dipancarkan BFF terdaftar di docs/05-response-codes.md dengan HTTP dan deskripsi
// yang sama (coding-standards §3.5; registry §5 butir 3–4).

import { describe, expect, test } from "vitest";
import { BFF_CODES, ERROR_CODES, UPSTREAM_CODES } from "./http.ts";
import { registry } from "./testing/registry.ts";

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

  test.each(Object.entries(UPSTREAM_CODES))("galat upstream %s memakai kode yang terdaftar untuk status itu", (status, c) => {
    expect(reg.get(c.rc)?.http).toEqual([Number(status)]);
  });

  test("ERROR_CODES sama dengan semua kode galat di registry (status dan pesan), dua arah", () => {
    const galat = [...reg.entries()].filter(([rc]) => rc !== "0000").map(([rc, b]) => [rc, b.http, b.message]);
    expect(galat.length).toBeGreaterThan(0);
    expect(Object.entries(ERROR_CODES).map(([rc, c]) => [rc, [c.http], c.message]).sort()).toEqual(galat.sort());
  });

  test("setiap status galat di registry punya kode galat upstream", () => {
    const status = new Set([...reg.values()].flatMap((b) => b.http).filter((h) => h >= 400));
    expect(new Set(Object.keys(UPSTREAM_CODES).map(Number))).toEqual(status);
  });
});
