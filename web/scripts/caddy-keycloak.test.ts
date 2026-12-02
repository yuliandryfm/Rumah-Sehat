// Test teks snippet Caddy rute Keycloak (KEPUTUSAN-788, TD-170). Dijalankan tanpa Docker dan tanpa biner caddy
// (verify/CI). Menjaga invarian mitigasi GHSA-ccrj-gw8r-854m: setiap reverse_proxy di snippet membuang header
// `traceparent` dan `tracestate` sebelum permintaan sampai ke Keycloak, dan tidak ada header lain yang
// diteruskan atau ditimpa di sini. Test ini tidak membuktikan snippet terpasang: Caddyfile host belum ada, dan
// test yang menolak reverse_proxy ke Keycloak tanpa snippet ini menyusul di A32-T9 (TD-170 butir 5).
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, test } from "vitest";

const direktori = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "infra", "caddy", "snippets");
/** Isi tanpa komentar dan baris kosong. */
const isi = readFileSync(join(direktori, "keycloak.caddy"), "utf8")
  .split("\n")
  .map((b) => b.replace(/#.*$/, "").trim())
  .filter((b) => b !== "");

describe("snippet Caddy rute Keycloak", () => {
  test("satu snippet, satu reverse_proxy, keduanya header trace dibuang di dalam blok reverse_proxy", () => {
    expect(isi).toEqual([
      "(keycloak_proxy) {",
      "reverse_proxy {args[0]} {",
      "header_up -traceparent",
      "header_up -tracestate",
      "}",
      "}",
    ]);
  });

  test("snippet lain tidak meneruskan ke Keycloak tanpa snippet ini", () => {
    for (const nama of readdirSync(direktori).filter((n) => n.endsWith(".caddy") && n !== "keycloak.caddy")) {
      const teks = readFileSync(join(direktori, nama), "utf8")
        .split("\n")
        .map((b) => b.replace(/#.*$/, ""))
        .join("\n");
      expect(teks, nama).not.toMatch(/keycloak/i);
    }
  });
});
