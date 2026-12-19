// @vitest-environment jsdom
// Test statis dan perilaku isian kode WhatsApp berkotak tema login korporat (permintaan owner Telegram 2026-12-08 06:10
// UTC). Tanpa Docker dan tanpa Keycloak (verify/CI): FreeMarker tidak dijalankan; markup macro rs-kode.ftl dirakit
// ulang di sini untuk menguji js/rsKodeKotak.js di jsdom. Perenderan sungguhan dan peramban nyata diuji
// infra/keycloak/test/keycloak_check.py (cek_halaman_wa_tema) dan web/e2e/korporat-otp-kotak.spec.ts.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { runInThisContext } from "node:vm";
import { beforeEach, describe, expect, test } from "vitest";

const akar = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const tema = join(akar, "infra", "keycloak", "themes", "ruang-sehat-korporat", "login");
const baca = (...p: string[]): string => readFileSync(join(...p), "utf8");
const tanpaKomentar = (ftl: string): string => ftl.replace(/<#--[\s\S]*?-->/g, "");

const properti = baca(tema, "theme.properties");
const macro = tanpaKomentar(baca(tema, "rs-kode.ftl"));
const halamanOtp = tanpaKomentar(baca(tema, "login-rs-wa-otp.ftl"));
const halamanEnroll = tanpaKomentar(baca(tema, "login-rs-wa-enroll.ftl"));
const skrip = baca(tema, "resources", "js", "rsKodeKotak.js");
const css = baca(tema, "resources", "css", "korporat.css");
const challengeMac = baca(
  akar,
  "infra",
  "keycloak",
  "providers",
  "rs-wa-otp",
  "src",
  "main",
  "java",
  "id",
  "ruangsehat",
  "keycloak",
  "waotp",
  "ChallengeMac.java",
);
const pesan = baca(tema, "messages", "messages_id.properties");

function nilaiProperti(isi: string, kunci: string): string[] {
  return isi
    .split("\n")
    .filter((b) => !b.trimStart().startsWith("#") && b.startsWith(`${kunci}=`))
    .map((b) => b.slice(kunci.length + 1).trim());
}

const panjang = Number(nilaiProperti(properti, "rsKodePanjang")[0]);

describe("tema korporat: panjang kode = provider rs-wa-otp", () => {
  test("rsKodePanjang sama dengan panjang tetap ChallengeMac.normalizeCode", () => {
    const blok = /static String normalizeCode\([\s\S]*?\n {4}\}/.exec(challengeMac)?.[0] ?? "";
    const dariProvider = [...blok.matchAll(/s\.length\(\) != (\d+)|i < (\d+);/g)].map((m) => Number(m[1] ?? m[2]));
    expect(dariProvider.length).toBe(2);
    expect(new Set(dariProvider)).toEqual(new Set([panjang]));
    expect(Number.isInteger(panjang) && panjang > 0).toBe(true);
  });

  test("teks bantuan menyebut panjang yang sama", () => {
    for (const k of ["rsWaBantuan", "rsWaBantuanTanpaNomor"]) {
      expect(nilaiProperti(pesan, k)[0], k).toContain(`kode ${String(panjang)} karakter`);
    }
  });
});

describe("tema korporat: markup isian kode berkotak (rs-kode.ftl)", () => {
  test("satu isian sungguhan dengan kontrak provider tetap: id/nama otp, one-time-code, batas dari properti", () => {
    expect(macro.match(/<input\b/g)).toHaveLength(1);
    for (const s of [
      'id="otp"',
      'name="otp"',
      'type="text"',
      'autocomplete="one-time-code"',
      'maxlength="${panjang?c}"',
      'autocapitalize="characters"',
      'spellcheck="false"',
      "required",
      "autofocus",
    ]) {
      expect(macro).toContain(s);
    }
    expect(macro).toContain("<#local panjang = properties.rsKodePanjang?trim?number>");
    // Kode berisi huruf (A-Z0-9): papan angka saja tidak dapat mengetik kode, jadi inputmode tetap text.
    expect(macro).toContain('inputmode="text"');
    expect(macro).not.toContain('inputmode="numeric"');
  });

  test("kotak dekoratif aria-hidden sejumlah panjang kode; galat menandai aria-invalid", () => {
    expect(macro).toMatch(/<div class="rs-kode__kotak" aria-hidden="true"><#list 1\.\.panjang as i><span class="rs-kode__sel"><\/span><\/#list><\/div>/);
    expect(macro).toContain('data-rs-kode="${panjang?c}"');
    expect(macro).toContain('<#if galat> aria-invalid="true"</#if>');
    expect(macro).toContain('<#if terhubung> aria-describedby="kc-rs-wa-feedback"</#if>');
    expect(macro).not.toMatch(/<script\b|\bon[a-z]+=/);
  });

  test("halaman kode dan langkah kode pendaftaran memakai macro yang sama, tanpa isian otp lain", () => {
    for (const t of [halamanOtp, halamanEnroll]) {
      expect(t).toContain('<#import "rs-kode.ftl" as kode>');
      expect(t).toMatch(/<label for="otp" class="rs-label">\$\{msg\("rsWaLabelKode"\)\}<\/label>\s*<@kode\.kotak /);
      expect(t).not.toContain('name="otp"');
      expect(t).not.toMatch(/maxlength="6"/);
    }
    expect(halamanOtp).toContain("<@kode.kotak galat=rsGagalKode ");
    expect(halamanEnroll).toContain("<@kode.kotak galat=messagesPerField.existsError('otp') ");
  });

  test("skrip dimuat dari origin Keycloak lewat theme.properties, tanpa jaringan atau HTML dinamis", () => {
    expect(nilaiProperti(properti, "scripts").map((v) => v.replace(/\?v=[0-9a-f]+/g, ""))).toEqual(["js/rsPasswordPressed.js js/rsKodeKotak.js js/rsWaKirim.js"]);
    expect(skrip).not.toMatch(/https?:\/\/|fetch\(|XMLHttpRequest|innerHTML|eval\(|new Function|localStorage|sessionStorage|console\./);
  });

  test("tanpa skrip kotak tersembunyi; kursor berkedip dimatikan saat prefers-reduced-motion", () => {
    expect(css).toMatch(/\.rs-kode__kotak \{\s*display: none;\s*\}/);
    expect(css).toMatch(/\.rs-kode--aktif \.rs-kode__kotak \{\s*display: flex;/);
    expect(css).toMatch(
      /@media \(prefers-reduced-motion: reduce\) \{\s*\.rs-kode__sel \{\s*transition: none;\s*\}\s*\.rs-kode__sel--aktif:not\(\.rs-kode__sel--isi\)::after \{\s*animation: none;/,
    );
  });
});

/** Markup hasil macro untuk `n` kotak (sama dengan rs-kode.ftl sesudah dirender). */
function pasangHalaman(n: number, galat = false, maks = n): HTMLInputElement {
  const sel = Array.from({ length: n }, () => '<span class="rs-kode__sel"></span>').join("");
  document.body.innerHTML = `<form><label for="otp">Kode dari WhatsApp</label>
    <div class="rs-isian rs-kode${galat ? " rs-kode--galat" : ""}" data-rs-kode="${String(n)}">
      <input id="otp" name="otp" type="text" class="rs-input rs-kode__isian" autocomplete="one-time-code" inputmode="text"
        maxlength="${String(maks)}"${galat ? ' aria-invalid="true"' : ""}>
      <div class="rs-kode__kotak" aria-hidden="true">${sel}</div>
    </div><button id="kc-login" type="submit">Masuk</button></form>`;
  // Skrip klasik dijalankan apa adanya di konteks global jsdom (seperti tag <script> di halaman).
  runInThisContext(skrip, { filename: "rsKodeKotak.js" });
  const isian = document.getElementById("otp");
  if (!(isian instanceof HTMLInputElement)) throw new Error("isian tidak ada");
  return isian;
}

const kotak = (): string[] => [...document.querySelectorAll(".rs-kode__sel")].map((e) => e.textContent);
const aktif = (): number => [...document.querySelectorAll(".rs-kode__sel")].findIndex((e) => e.classList.contains("rs-kode__sel--aktif"));

/** Ketikan satu karakter di posisi pilihan, seperti peramban (beforeinput lalu input). */
function ketik(isian: HTMLInputElement, c: string): void {
  const sebelum = new InputEvent("beforeinput", { inputType: "insertText", data: c, cancelable: true, bubbles: true });
  if (!isian.dispatchEvent(sebelum)) return;
  const a = isian.selectionStart ?? isian.value.length;
  const b = isian.selectionEnd ?? a;
  const baru = isian.value.slice(0, a) + c + isian.value.slice(b);
  if (baru.length > isian.maxLength) return;
  isian.value = baru;
  isian.setSelectionRange(a + 1, a + 1);
  isian.dispatchEvent(new Event("input", { bubbles: true }));
}

function hapusMundur(isian: HTMLInputElement): void {
  const a = isian.selectionStart ?? 0;
  const b = isian.selectionEnd ?? a;
  const mulai = a === b ? Math.max(0, a - 1) : a;
  isian.value = isian.value.slice(0, mulai) + isian.value.slice(b);
  isian.setSelectionRange(mulai, mulai);
  isian.dispatchEvent(new Event("input", { bubbles: true }));
}

function tombol(isian: HTMLInputElement, key: string): boolean {
  return isian.dispatchEvent(new KeyboardEvent("keydown", { key, cancelable: true, bubbles: true }));
}

function tempel(isian: HTMLInputElement, teks: string): boolean {
  const e = new Event("paste", { cancelable: true, bubbles: true });
  Object.defineProperty(e, "clipboardData", { value: { getData: () => teks } });
  return isian.dispatchEvent(e);
}

describe("js/rsKodeKotak.js (jsdom)", () => {
  beforeEach(() => {
    document.body.innerHTML = "";
  });

  test("mengaktifkan kotak, isian tetap satu dan bernama otp; kotak aktif hanya saat fokus", () => {
    const isian = pasangHalaman(panjang);
    expect(document.querySelector(".rs-kode")?.classList.contains("rs-kode--aktif")).toBe(true);
    expect(document.querySelectorAll('input[name="otp"]')).toHaveLength(1);
    expect(kotak()).toEqual(Array<string>(panjang).fill(""));
    expect(aktif()).toBe(-1);
    isian.focus();
    expect(aktif()).toBe(0);
    isian.blur();
    expect(aktif()).toBe(-1);
  });

  test("ketikan huruf kecil menjadi huruf besar per kotak; pemisah ditolak", () => {
    const isian = pasangHalaman(panjang);
    isian.focus();
    for (const c of "a7-k ") ketik(isian, c);
    expect(isian.value).toBe("A7K");
    expect(kotak().slice(0, 4)).toEqual(["A", "7", "K", ""]);
    expect(aktif()).toBe(3);
  });

  test("backspace menghapus kotak sebelumnya dan pindah ke kotak itu", () => {
    const isian = pasangHalaman(panjang);
    isian.focus();
    for (const c of "A7K") ketik(isian, c);
    hapusMundur(isian);
    expect(isian.value).toBe("A7");
    expect(aktif()).toBe(2);
    hapusMundur(isian);
    expect(aktif()).toBe(1);
  });

  test("panah kiri/kanan, Home, End berpindah kotak; ketikan menimpa kotak terpilih", () => {
    const isian = pasangHalaman(panjang);
    isian.focus();
    for (const c of "A7K") ketik(isian, c);
    expect(tombol(isian, "ArrowLeft")).toBe(false);
    expect(aktif()).toBe(2);
    expect([isian.selectionStart, isian.selectionEnd]).toEqual([2, 3]);
    tombol(isian, "ArrowLeft");
    ketik(isian, "x");
    expect(isian.value).toBe("AXK");
    expect(aktif()).toBe(2);
    tombol(isian, "Home");
    expect(aktif()).toBe(0);
    tombol(isian, "End");
    expect(aktif()).toBe(3);
    tombol(isian, "ArrowRight");
    expect(aktif()).toBe(3);
  });

  test("tempel kode lengkap dengan spasi dan tanda hubung mengisi semua kotak", () => {
    const isian = pasangHalaman(panjang);
    isian.focus();
    ketik(isian, "Z");
    const kode = "q2w3e4r5t6y7".slice(0, panjang);
    expect(tempel(isian, ` ${kode.slice(0, 3)}-${kode.slice(3)} `)).toBe(false);
    expect(isian.value).toBe(kode.toUpperCase());
    expect(kotak().join("")).toBe(kode.toUpperCase());
    expect(aktif()).toBe(panjang - 1);
    // Kotak terakhir terpilih: ketikan menimpanya, bukan ditolak batas panjang.
    ketik(isian, "9");
    expect(isian.value).toBe(`${kode.toUpperCase().slice(0, -1)}9`);
  });

  test("isi otomatis one-time-code (nilai diset peramban lalu input) dirapikan", () => {
    const isian = pasangHalaman(panjang);
    isian.value = "ab-12c3";
    isian.dispatchEvent(new Event("input", { bubbles: true }));
    expect(isian.value).toBe("AB12C3".slice(0, panjang));
  });

  test("galat dari server: aria-invalid dan warna galat dilepas saat kode diubah", () => {
    const isian = pasangHalaman(panjang, true);
    expect(isian.getAttribute("aria-invalid")).toBe("true");
    isian.focus();
    ketik(isian, "A");
    expect(isian.hasAttribute("aria-invalid")).toBe(false);
    expect(document.querySelector(".rs-kode")?.classList.contains("rs-kode--galat")).toBe(false);
  });

  test("NEGATIF: jumlah kotak tidak sama dengan maxlength = tidak diaktifkan (isian biasa tetap dipakai)", () => {
    pasangHalaman(panjang, false, panjang + 1);
    expect(document.querySelector(".rs-kode")?.classList.contains("rs-kode--aktif")).toBe(false);
  });
});
