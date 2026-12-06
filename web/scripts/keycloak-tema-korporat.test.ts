// Test statis tema login realm korporat: tautan "Tidak dapat masuk? Ajukan pemulihan akses" (A32-T15 P11, ADR-032
// butir 7.3 Pengajuan, rancangan K-07/K-20; KEPUTUSAN-1262). Tanpa Docker dan tanpa Keycloak (verify/CI): FreeMarker
// tidak dijalankan di sini, jadi penjaga skema dibaca dari templat lalu dievaluasi ulang dengan regex yang sama.
// Perenderan sungguhan diuji `scripts/e2e-korporat.sh` (web/e2e/korporat-pemulihan.spec.ts, variabel diisi).
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, test } from "vitest";

const akar = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const tema = join(akar, "infra", "keycloak", "themes", "ruang-sehat-korporat", "login");
const baca = (...p: string[]): string => readFileSync(join(...p), "utf8");
const loginFtl = baca(tema, "login.ftl");
const properti = baca(tema, "theme.properties");
const pesan = baca(tema, "messages", "messages_id.properties");

/** Templat tanpa komentar FreeMarker `<#-- ... -->`. */
const templat = loginFtl.replace(/<#--[\s\S]*?-->/g, "");

/** Nilai kunci berkas properties (baris `kunci=nilai`, tanpa komentar). */
function nilaiProperti(isi: string, kunci: string): string[] {
  return isi
    .split("\n")
    .filter((b) => !b.trimStart().startsWith("#") && b.startsWith(`${kunci}=`))
    .map((b) => b.slice(kunci.length + 1));
}

/** Kondisi `<#if ...>` yang memakai variabel `nama` sebagai syarat skema. */
function penjaga(nama: string): string {
  const m = new RegExp(`<#if (${nama}\\?starts_with\\([^>]*)>`).exec(templat);
  expect(m, `penjaga ${nama} ada`).not.toBeNull();
  return m?.[1] ?? "";
}

/**
 * Evaluasi ulang penjaga FreeMarker `v?starts_with("https://") || v?matches("<regex>")` atas nilai yang sudah di-trim.
 * `?matches` FreeMarker mencocokkan seluruh string (regex Java); pola ini juga sah sebagai regex JavaScript.
 */
function lolosPenjaga(kondisi: string, nilai: string): boolean {
  const awalan = /\?starts_with\("([^"]+)"\)/.exec(kondisi)?.[1];
  const pola = /\?matches\("((?:[^"\\]|\\.)+)"\)/.exec(kondisi)?.[1];
  if (awalan === undefined || pola === undefined) throw new Error("bentuk penjaga berubah");
  // Literal string FreeMarker: `\\` = satu garis miring terbalik.
  const regex = new RegExp(pola.replace(/\\\\/g, "\\"));
  const v = nilai.trim();
  return v.startsWith(awalan) || regex.test(v);
}

describe("tema login korporat: tautan pemulihan akses (A32-T15 P11)", () => {
  // trace: A32-T15 P11 AC (rancangan §6 P11), K-07
  test("URL dari variabel lingkungan Keycloak lewat theme.properties, tanpa host di kode", () => {
    expect(nilaiProperti(properti, "rsBantuanAksesUrl")).toEqual(["${env.RS_KC_KORPORAT_BANTUAN_AKSES_URL}"]);
    expect(templat).toContain("<#assign rsBantuanAksesUrl = (properties.rsBantuanAksesUrl!'')?trim>");
    expect(loginFtl).not.toMatch(/https?:\/\/(?!www\.w3\.org|127\.0\.0\.1|localhost)[A-Za-z0-9]/);
  });

  test("teks tautan persis dari berkas pesan", () => {
    expect(nilaiProperti(pesan, "rsTidakDapatMasuk")).toEqual(["Tidak dapat masuk?"]);
    expect(nilaiProperti(pesan, "rsAjukanPemulihan")).toEqual(["Ajukan pemulihan akses"]);
    expect(templat).toMatch(/\$\{msg\("rsTidakDapatMasuk"\)\} <a id="kc-bantuan-akses" [^>]*>\$\{msg\("rsAjukanPemulihan"\)\}<\/a>/);
  });

  test("penjaga skema sama persis dengan tautan Daftarkan perusahaan", () => {
    const daftar = penjaga("rsDaftarUrl").replaceAll("rsDaftarUrl", "V");
    const bantuan = penjaga("rsBantuanAksesUrl").replaceAll("rsBantuanAksesUrl", "V");
    expect(bantuan).toBe(daftar);
  });

  test("tautan hanya dirender di dalam penjaga, sekali, tanpa cabang lain dan dengan href dari properti saja", () => {
    expect(templat.match(/id="kc-bantuan-akses"/g)).toHaveLength(1);
    const buka = `<#if ${penjaga("rsBantuanAksesUrl")}>`;
    const awal = templat.indexOf(buka);
    expect(awal).toBeGreaterThanOrEqual(0);
    const tutup = templat.indexOf("</#if>", awal);
    // Isi di antara `<#if ...>` dan `</#if>` pertama sesudahnya.
    const blok = templat.slice(awal + buka.length, tutup);
    expect(blok).toContain('id="kc-bantuan-akses"');
    expect(blok).not.toMatch(/<#(else|elseif|if)\b/);
    expect(blok).toContain('href="${rsBantuanAksesUrl}"');
    expect(blok).toContain('rel="noopener noreferrer"');
    // Di luar blok tidak ada pemakaian URL lain.
    expect(templat.replace(blok, "")).not.toContain("${rsBantuanAksesUrl}");
  });

  test("hanya https:// atau loopback lokal berhost persis yang merender tautan; kosong atau tidak diset tidak", () => {
    const kondisi = penjaga("rsBantuanAksesUrl");
    for (const sah of [
      "https://korporat.contoh.invalid/bantuan-akses",
      "  https://korporat.contoh.invalid/bantuan-akses  ",
      "http://127.0.0.1:3002/bantuan-akses",
      "http://localhost/bantuan-akses",
    ]) {
      expect(lolosPenjaga(kondisi, sah), sah).toBe(true);
    }
    for (const tolak of [
      "",
      "   ",
      // Variabel tidak diset: Keycloak membiarkan teks substitusi apa adanya.
      "${env.RS_KC_KORPORAT_BANTUAN_AKSES_URL}",
      "http://korporat.contoh.invalid/bantuan-akses",
      "HTTPS://korporat.contoh.invalid/bantuan-akses",
      "http://127.0.0.1.contoh.invalid/bantuan-akses",
      "http://localhost.contoh.invalid/bantuan-akses",
      "http://127.0.0.1@contoh.invalid/",
      "javascript:alert(1)",
      "//korporat.contoh.invalid/bantuan-akses",
      "/bantuan-akses",
    ]) {
      expect(lolosPenjaga(kondisi, tolak), tolak).toBe(false);
    }
  });

  test("lokal dan keycloak-check tidak mengisi variabel (fitur mati = tanpa tautan); e2e mengisinya", () => {
    expect(baca(akar, "infra", "local", "compose.yaml")).not.toContain("RS_KC_KORPORAT_BANTUAN_AKSES_URL");
    expect(baca(akar, "scripts", "keycloak-check.sh")).not.toContain("RS_KC_KORPORAT_BANTUAN_AKSES_URL");
    expect(baca(akar, "scripts", "e2e-korporat.sh")).toMatch(/-e RS_KC_KORPORAT_BANTUAN_AKSES_URL="\$KORPORAT_ORIGIN\/bantuan-akses"/);
  });
});
