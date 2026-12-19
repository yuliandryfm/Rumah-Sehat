// Test teks snippet Caddy webhook WhatsApp Cloud API (TD-785, ADR-037 butir 8a). Dijalankan tanpa Docker dan tanpa
// biner caddy (verify/CI). Validasi sintaks dengan `caddy adapt` (image caddy:2.11.9) dilakukan manual dan dicatat di
// laporan TD-785; test ini menjaga invarian keamanannya agar tidak hilang saat berkas diubah.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, test } from "vitest";

const akar = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "infra");
const mentah = readFileSync(join(akar, "caddy", "snippets", "whatsapp-webhook.caddy"), "utf8");
/** Isi tanpa komentar dan baris kosong. */
const isi = mentah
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

describe("snippet Caddy webhook WhatsApp Cloud API", () => {
  test("hanya dua matcher persis (POST dan GET) di path webhook, tanpa wildcard, satu snippet", () => {
    expect(isi.filter((b) => b.startsWith("path "))).toEqual([
      "path /v1/webhooks/whatsapp/inbound",
      "path /v1/webhooks/whatsapp/inbound",
    ]);
    expect(isi.filter((b) => b.startsWith("method "))).toEqual(["method POST", "method GET"]);
    expect(isi.filter((b) => b.startsWith("handle "))).toEqual(["handle @rs_wa_webhook_post {", "handle @rs_wa_webhook_get {"]);
    expect(isi.filter((b) => /^\(.*\)\s*\{$/.test(b))).toEqual(["(whatsapp_webhook) {"]);
    expect(isi.join("\n")).not.toMatch(/\*\s*$|path [^\n]*\*|\/otp\/|trusted_proxies|handle_path/m);
  });

  test("POST: path tetap tanpa query, badan dibatasi 3MiB, keduanya SEBELUM reverse_proxy tunggal", () => {
    const b = blokHandle("rs_wa_webhook_post");
    const iRewrite = b.indexOf("rewrite * /v1/webhooks/whatsapp/inbound?");
    const iBatas = b.indexOf("max_size 3MiB");
    const iProxy = b.findIndex((x) => x.startsWith("reverse_proxy "));
    expect(iRewrite).toBeGreaterThanOrEqual(0);
    expect(iBatas).toBeGreaterThanOrEqual(0);
    expect(iProxy).toBeGreaterThan(iRewrite);
    expect(iProxy).toBeGreaterThan(iBatas);
    expect(b.filter((x) => x.startsWith("reverse_proxy "))).toEqual(["reverse_proxy {args[0]} {"]);
    // Badan disangga penuh di Caddy (sama dengan batas) di dalam blok reverse_proxy (BLOKIR-1b).
    expect(b.slice(iProxy + 1, iProxy + 3)).toEqual(["request_buffers 3MiB", "}"]);
    expect(b).not.toContain("log_skip");
  });

  test("GET: path tetap dengan query dipertahankan (tanpa `?`), badan kecil, reverse_proxy tunggal", () => {
    const b = blokHandle("rs_wa_webhook_get");
    const iRewrite = b.indexOf("rewrite * /v1/webhooks/whatsapp/inbound");
    const iBatas = b.indexOf("max_size 1KB");
    const iProxy = b.findIndex((x) => x.startsWith("reverse_proxy "));
    expect(iRewrite).toBeGreaterThanOrEqual(0);
    expect(iBatas).toBeGreaterThanOrEqual(0);
    expect(iProxy).toBeGreaterThan(iRewrite);
    expect(iProxy).toBeGreaterThan(iBatas);
    expect(b.filter((x) => x.startsWith("reverse_proxy "))).toEqual(["reverse_proxy {args[0]}"]);
    // Query GET memuat verify token: rute ini tidak masuk log akses.
    expect(b[0]).toBe("log_skip");
  });

  test("Caddyfile lokal: hanya snippet webhook dan 404 untuk selain itu, tanpa HTTPS otomatis dan admin", () => {
    const lokal = readFileSync(join(akar, "local", "caddy", "Caddyfile"), "utf8")
      .split("\n")
      .map((b) => b.replace(/#.*$/, "").trim())
      .filter((b) => b !== "");
    expect(lokal).toContain("auto_https off");
    expect(lokal).toContain("admin off");
    expect(lokal).toContain("import whatsapp_webhook otp-relay-webhook:8080");
    expect(lokal).toContain("respond 404");
    expect(lokal.filter((b) => b.startsWith("reverse_proxy"))).toEqual([]);
  });
});
