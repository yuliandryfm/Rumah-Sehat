// Satu sumber kode respons (ADR-034 butir 8): docs/05-response-codes.md. Backend dibandingkan dua arah dengan
// dokumen itu di crates/envelope/tests/registry.rs, spesifikasi OpenAPI (sumber klien hasil generate) di
// apps/rs-backend/tests/openapi_response_codes.rs, dan konstanta BFF di bff-auth/src/codes.test.ts. Test ini
// menjaga sisa web: konstanta `RC` dan kode yang tertulis harfiah di kode serta test.

import { readFileSync, readdirSync } from "node:fs";
import { join, relative } from "node:path";
import { describe, expect, test } from "vitest";
import { RC } from "./amplop.ts";

const WEB = new URL("../../../", import.meta.url).pathname;
const REGISTRY_DOC = new URL("../../../../docs/05-response-codes.md", import.meta.url);

function registry(): Map<string, { http: number[]; message: string }> {
  const out = new Map<string, { http: number[]; message: string }>();
  for (const line of readFileSync(REGISTRY_DOC, "utf8").split("\n")) {
    const m = /^\|\s*`(\d{4})`\s*\|\s*(\d{3}(?:\/\d{3})*)\s*\|\s*([^|]+?)\s*\|/.exec(line.trim());
    if (m?.[1] !== undefined && m[2] !== undefined && m[3] !== undefined) {
      out.set(m[1], { http: m[2].split("/").map(Number), message: m[3] });
    }
  }
  return out;
}

/** Berkas tempat kode boleh ditulis harfiah; isinya dibandingkan dengan registry oleh test masing-masing. */
const CONSTANT_FILES = ["packages/api-client/src/amplop.ts", "packages/bff-auth/src/http.ts"];
/** Penanda baris test yang sengaja memakai kode atau pesan tidak sah (kasus negatif). */
const NEGATIVE = "rc-uji-negatif";

function sources(dir: string, out: string[] = []): string[] {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    if (["node_modules", ".next", "generated", "dist", "coverage"].includes(e.name)) continue;
    const p = join(dir, e.name);
    if (e.isDirectory()) sources(p, out);
    else if (/\.(ts|tsx)$/.test(e.name)) out.push(p);
  }
  return out;
}

const isTest = (path: string): boolean => /\.test\.tsx?$/.test(path) || path.includes("/testing/");

/** Jumlah kode yang diperiksa di test (supaya pemeriksa yang tidak menemukan apa pun ketahuan). */
let checkedInTests = 0;

/**
 * Pelanggaran di satu berkas: kode harfiah di luar berkas konstanta, kode tidak terdaftar, pesan berbeda. Penanda
 * kasus negatif hanya berlaku di berkas test.
 */
export function violations(path: string, text: string, reg: ReturnType<typeof registry>): string[] {
  const out: string[] = [];
  text.split("\n").forEach((line, i) => {
    if (isTest(path) && line.includes(NEGATIVE)) return;
    const at = `${path}:${String(i + 1)}`;
    if (!isTest(path)) {
      // Komentar boleh menyebut kode (dokumentasi); yang dilarang kode di ekspresi.
      const trimmed = line.trim();
      if (trimmed.startsWith("*") || trimmed.startsWith("/*") || trimmed.startsWith("//")) return;
      for (const m of line.matchAll(/(["'`])(\d{4})\1/g)) out.push(`${at}: kode harfiah ${m[2] ?? ""} di luar berkas konstanta`);
      return;
    }
    const q = String.raw`\\?["'\x60]`;
    for (const m of line.matchAll(new RegExp(String.raw`(?:\brc${q}?\s*:\s*|amplopGalat\(\s*)${q}(\d{4})${q}`, "g"))) {
      const rc = m[1] ?? "";
      checkedInTests += 1;
      if (!reg.has(rc)) out.push(`${at}: kode ${rc} tidak terdaftar`);
    }
    for (const m of line.matchAll(new RegExp(String.raw`\brc${q}?\s*:\s*${q}(\d{4})${q}\s*,\s*${q}?message${q}?\s*:\s*${q}([^"'\x60\\]*)${q}`, "g"))) {
      const [rc, message] = [m[1] ?? "", m[2] ?? ""];
      const expected = reg.get(rc)?.message;
      if (expected !== undefined && expected !== message) out.push(`${at}: pesan ${rc} "${message}", registry "${expected}"`);
    }
  });
  return out;
}

describe("kode respons di web", () => {
  const reg = registry();

  test("registry dan RC tidak kosong", () => {
    expect(reg.size).toBeGreaterThan(10);
    expect(Object.keys(RC).length).toBeGreaterThan(0);
  });

  test.each(Object.entries(RC))("RC.%s (%s) terdaftar", (_n, rc) => {
    expect(reg.has(rc)).toBe(true);
  });

  test("tidak ada kode harfiah di luar berkas konstanta, dan kode serta pesan di test sama dengan registry", () => {
    const files = sources(WEB)
      .map((p) => relative(WEB, p))
      // Berkas ini sendiri dilewati: test dirinya memuat penyimpangan sebagai data uji.
      .filter((p) => !CONSTANT_FILES.includes(p) && p !== "packages/api-client/src/kode-respons.test.ts");
    expect(files.filter((p) => isTest(p)).length).toBeGreaterThan(10);
    expect(files.filter((p) => !isTest(p)).length).toBeGreaterThan(10);
    checkedInTests = 0;
    const found = files.flatMap((p) => violations(p, readFileSync(join(WEB, p), "utf8"), reg));
    expect(found).toEqual([]);
    expect(checkedInTests).toBeGreaterThan(10);
  });

  test("pemeriksa menangkap setiap jenis penyimpangan", () => {
    expect(violations("a/klien.ts", 'if (kode === "3112") {}', reg)).toHaveLength(1);
    expect(violations("a/klien.ts", "const x = 1;", reg)).toEqual([]);
    expect(violations("a/klien.ts", " * 409 `3112` berarti Aktif", reg)).toEqual([]);
    expect(violations("a/x.test.ts", 'amplopGalat("8888")', reg)).toHaveLength(1);
    expect(violations("a/x.test.ts", "{ rc: '7777' }", reg)).toHaveLength(1);
    expect(violations("a/x.test.ts", String.raw`'{"metadata":{"rc":"6666"}}'`, reg)).toHaveLength(1);
    expect(violations("a/x.test.ts", '{ rc: "3001", message: "Data hilang" }', reg)).toHaveLength(1);
    expect(violations("a/x.test.ts", String.raw`'{"rc":"3001","message":"Data hilang"}'`, reg)).toHaveLength(1);
    expect(violations("a/x.test.ts", '{ rc: "3001", message: "Data tidak ditemukan" }', reg)).toEqual([]);
    expect(violations("a/x.test.ts", `{ rc: "8888" } // ${NEGATIVE}`, reg)).toEqual([]);
    // Penanda di kode non-test tidak membebaskan apa pun.
    expect(violations("a/klien.ts", `if (kode === "3112") {} // ${NEGATIVE}`, reg)).toHaveLength(1);
    expect(violations("a/testing/x.ts", `{ rc: "8888" } // ${NEGATIVE}`, reg)).toEqual([]);
  });
});
