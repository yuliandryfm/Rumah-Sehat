// Test teks snippet Caddy pendaftaran publik korporat (F1-T103, ADR-031, review T1 B1/B4). Dijalankan tanpa
// Docker dan tanpa biner caddy (verify/CI). Validasi sintaks dengan `caddy adapt` (image caddy:2.11.9) dilakukan
// manual dan dicatat di ADR-031; test ini menjaga invarian keamanannya agar tidak hilang saat berkas diubah.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, test } from "vitest";

const berkas = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "infra", "caddy", "snippets", "korporat-pendaftaran-publik.caddy");
/** Isi tanpa komentar dan baris kosong. */
const isi = readFileSync(berkas, "utf8")
  .split("\n")
  .map((b) => b.replace(/#.*$/, "").trim())
  .filter((b) => b !== "");

/** Isi blok `handle @nama { ... }` (satu tingkat kurung kurawal bersarang). */
function blokHandle(nama: string): string[] {
  const awal = isi.indexOf(`handle @${nama} {`);
  expect(awal, `handle @${nama} ada`).toBeGreaterThanOrEqual(0);
  const hasil: string[] = [];
  let kedalaman = 1;
  for (const baris of isi.slice(awal + 1)) {
    if (baris.endsWith("{")) kedalaman += 1;
    if (baris === "}") kedalaman -= 1;
    if (kedalaman === 0) break;
    hasil.push(baris);
  }
  return hasil;
}

describe("snippet Caddy pendaftaran publik korporat", () => {
  test("hanya dua matcher, persis (tanpa wildcard), dengan metode", () => {
    expect(isi.filter((b) => b.startsWith("path "))).toEqual([
      "path /v1/public/corporate-registrations",
      "path /v1/public/corporate-registrations/consent-text",
    ]);
    expect(isi.filter((b) => b.startsWith("method "))).toEqual(["method POST", "method GET HEAD"]);
    expect(isi.join("\n")).not.toMatch(/\*\s*$|path [^\n]*\*/m);
    expect(isi.filter((b) => b.startsWith("handle "))).toEqual(["handle @rs_pendaftaran_kirim {", "handle @rs_pendaftaran_teks {"]);
  });

  test.each([
    ["rs_pendaftaran_kirim", "/v1/public/corporate-registrations?"],
    ["rs_pendaftaran_teks", "/v1/public/corporate-registrations/consent-text?"],
  ])("handle @%s: URI ditulis ulang ke path tetap tanpa query dan badan dibatasi SEBELUM reverse_proxy", (nama, uri) => {
    const b = blokHandle(nama);
    const iRewrite = b.indexOf(`rewrite * ${uri}`);
    const iBatas = b.indexOf("max_size 16KB");
    const iProxy = b.findIndex((x) => x.startsWith("reverse_proxy "));
    expect(iRewrite).toBeGreaterThanOrEqual(0);
    expect(iBatas).toBeGreaterThanOrEqual(0);
    expect(iProxy).toBeGreaterThan(iRewrite);
    expect(iProxy).toBeGreaterThan(iBatas);
    expect(b.filter((x) => x.startsWith("reverse_proxy "))).toEqual(["reverse_proxy {args[0]}"]);
  });
});

// A32-T15 bagian P2 (ADR-032 butir 7.3; Q-U1 = A, KEPUTUSAN-1000; KEPUTUSAN-1001): snippet rute publik pemulihan
// akses HR. Blok terpisah supaya invarian snippet pendaftaran di atas tidak berubah. Validasi sintaks `caddy adapt`
// (image caddy:2.11.9) dicatat di kepala snippet dan SRC-1744.
const berkasPemulihan = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "infra", "caddy", "snippets", "korporat-pemulihan-publik.caddy");
/** Isi snippet pemulihan tanpa komentar dan baris kosong. */
const isiPemulihan = readFileSync(berkasPemulihan, "utf8")
  .split("\n")
  .map((b) => b.replace(/#.*$/, "").trim())
  .filter((b) => b !== "");

/** Isi blok `<pembuka> { ... }` di snippet pemulihan (satu tingkat kurung kurawal bersarang). */
function blokPemulihan(pembuka: string): string[] {
  const awal = isiPemulihan.indexOf(`${pembuka} {`);
  expect(awal, `${pembuka} ada`).toBeGreaterThanOrEqual(0);
  const hasil: string[] = [];
  let kedalaman = 1;
  for (const baris of isiPemulihan.slice(awal + 1)) {
    if (baris.endsWith("{")) kedalaman += 1;
    if (baris === "}") kedalaman -= 1;
    if (kedalaman === 0) break;
    hasil.push(baris);
  }
  return hasil;
}

const RUTE_AJUKAN = "/v1/public/corporate-access-recovery-requests";
const RUTE_BATAL = "/v1/public/corporate-access-recovery-cancellations";

describe("snippet Caddy pemulihan akses HR publik (A32-T15)", () => {
  // trace: ADR-032 7.3 Pengajuan; ADR-032 7.3 Masa tunggu (tautan "Bukan saya, batalkan")
  test("isi persis: satu snippet, dua matcher POST path persis, dua handle (tanpa direktif lain)", () => {
    expect(isiPemulihan).toEqual([
      "(korporat_pemulihan_publik) {",
      "@rs_pemulihan_ajukan {",
      "method POST",
      `path ${RUTE_AJUKAN}`,
      "}",
      "@rs_pemulihan_batal {",
      "method POST",
      `path ${RUTE_BATAL}`,
      "}",
      "handle @rs_pemulihan_ajukan {",
      `rewrite * ${RUTE_AJUKAN}?`,
      "request_body {",
      "max_size 16KB",
      "}",
      "reverse_proxy {args[0]}",
      "}",
      "handle @rs_pemulihan_batal {",
      `rewrite * ${RUTE_BATAL}?`,
      "request_body {",
      "max_size 16KB",
      "}",
      "reverse_proxy {args[0]}",
      "}",
      "}",
    ]);
  });

  test("negatif (S-08): rute batal dan rute ajukan tidak menerima GET, HEAD, atau metode lain selain POST", () => {
    expect(blokPemulihan("@rs_pemulihan_batal")).toEqual(["method POST", `path ${RUTE_BATAL}`]);
    expect(blokPemulihan("@rs_pemulihan_ajukan")).toEqual(["method POST", `path ${RUTE_AJUKAN}`]);
    expect(isiPemulihan.filter((b) => b.startsWith("method "))).toEqual(["method POST", "method POST"]);
    expect(isiPemulihan.join("\n")).not.toMatch(/\b(GET|HEAD|PUT|PATCH|DELETE|OPTIONS)\b/);
  });

  test("negatif: tanpa wildcard path, tanpa matcher atau handle lain, tanpa trusted_proxies", () => {
    expect(isiPemulihan.filter((b) => b.startsWith("path "))).toEqual([`path ${RUTE_AJUKAN}`, `path ${RUTE_BATAL}`]);
    expect(isiPemulihan.join("\n")).not.toMatch(/\*\s*$|path [^\n]*\*/m);
    expect(isiPemulihan.filter((b) => b.startsWith("@"))).toEqual(["@rs_pemulihan_ajukan {", "@rs_pemulihan_batal {"]);
    expect(isiPemulihan.filter((b) => b.startsWith("handle"))).toEqual(["handle @rs_pemulihan_ajukan {", "handle @rs_pemulihan_batal {"]);
    expect(isiPemulihan.join("\n")).not.toMatch(/trusted_proxies|header_up|handle_path|\bheader\b|\blog\b/);
  });

  test.each([
    ["@rs_pemulihan_ajukan", `${RUTE_AJUKAN}?`],
    ["@rs_pemulihan_batal", `${RUTE_BATAL}?`],
  ])("handle %s: URI ditulis ulang ke path tetap tanpa query dan badan dibatasi 16 KB SEBELUM reverse_proxy tunggal", (nama, uri) => {
    const b = blokPemulihan(`handle ${nama}`);
    const iRewrite = b.indexOf(`rewrite * ${uri}`);
    const iBatas = b.indexOf("max_size 16KB");
    const iProxy = b.findIndex((x) => x.startsWith("reverse_proxy "));
    expect(iRewrite).toBeGreaterThanOrEqual(0);
    expect(iBatas).toBeGreaterThanOrEqual(0);
    expect(iProxy).toBeGreaterThan(iRewrite);
    expect(iProxy).toBeGreaterThan(iBatas);
    expect(b.filter((x) => x.startsWith("reverse_proxy "))).toEqual(["reverse_proxy {args[0]}"]);
  });

  test("kepala berkas menulis ketergantungan TRUSTED_PROXY_CIDRS (review keamanan A32-T15 S-04) dan cara impor", () => {
    const teks = readFileSync(berkasPemulihan, "utf8");
    expect(teks).toMatch(/TRUSTED_PROXY_CIDRS/);
    expect(teks).toMatch(/import snippets\/korporat-pemulihan-publik\.caddy/);
    expect(teks).toMatch(/import korporat_pemulihan_publik /);
  });
});
