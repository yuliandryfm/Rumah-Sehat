// Penanda versi aset tema login Keycloak (web/scripts/keycloak-versi-aset.mjs). Segmen /resources/<versi>/ Keycloak
// 26.8.2 diturunkan dari versi Keycloak, bukan dari isi tema, dan sumber daya di-cache 30 hari: tanpa penanda ?v= yang
// ikut isi berkas, CSS/JS lama dipakai bersama templat baru (kejadian demo 2026-12-09, layar kode WhatsApp korporat).
// Test ini GAGAL bila isi CSS/JS/gambar/font tema berubah tanpa penanda versinya diperbarui. Perenderan sungguhan
// (halaman login merujuk URL ber-versi, URL itu tersaji 200 dengan isi repo) diuji infra/keycloak/test/keycloak_check.py.
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync, appendFileSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import { DIREKTORI_TEMA, hashBerkas, perbaruiVersiAset, periksaVersiAset } from "./keycloak-versi-aset.mjs";

const login = (themes: string, tema: string, ...p: string[]): string => join(themes, tema, "login", ...p);
const nilai = (isi: string, kunci: string): string =>
  isi
    .split("\n")
    .find((b) => b.startsWith(`${kunci}=`))
    ?.slice(kunci.length + 1)
    .trim() ?? "";

describe("tema repo", () => {
  test("setiap rujukan ke berkas tema repo membawa penanda versi yang sesuai isi berkas", () => {
    const { galat } = periksaVersiAset(DIREKTORI_TEMA);
    expect(galat.map((g) => `${g.berkas}:${String(g.baris)}: ${g.pesan}`)).toEqual([]);
  });

  test("CSS/JS halaman kode WhatsApp korporat dirujuk dengan hash isinya; bawaan Keycloak tanpa penanda", () => {
    const properti = readFileSync(login(DIREKTORI_TEMA, "ruang-sehat-korporat", "theme.properties"), "utf8");
    const h = (tema: string, rel: string): string => hashBerkas(login(DIREKTORI_TEMA, tema, "resources", rel));
    expect(nilai(properti, "styles").split(" ")).toEqual([
      "css/styles.css",
      `css/tokens.css?v=${h("ruang-sehat", "css/tokens.css")}`,
      `css/ruang-sehat.css?v=${h("ruang-sehat", "css/ruang-sehat.css")}`,
      `css/korporat.css?v=${h("ruang-sehat-korporat", "css/korporat.css")}`,
    ]);
    expect(nilai(properti, "scripts").split(" ")).toEqual([
      `js/rsPasswordPressed.js?v=${h("ruang-sehat-korporat", "js/rsPasswordPressed.js")}`,
      `js/rsKodeKotak.js?v=${h("ruang-sehat-korporat", "js/rsKodeKotak.js")}`,
      `js/rsWaKirim.js?v=${h("ruang-sehat-korporat", "js/rsWaKirim.js")}`,
    ]);
    expect(h("ruang-sehat", "css/tokens.css")).toMatch(/^[0-9a-f]{10}$/);
  });
});

describe("salinan sementara tema (skenario negatif)", () => {
  let akar: string;
  let themes: string;
  const periksa = (): string[] => periksaVersiAset(themes, akar).galat.map((g) => `${g.berkas}: ${g.pesan}`);
  const baca = (...p: string[]): string => readFileSync(join(themes, ...p), "utf8");
  const tulis = (isi: string, ...p: string[]): void => {
    writeFileSync(join(themes, ...p), isi);
  };

  beforeEach(() => {
    akar = mkdtempSync(join(tmpdir(), "rs-versi-aset-"));
    themes = join(akar, "infra", "keycloak", "themes");
    cpSync(DIREKTORI_TEMA, themes, { recursive: true });
  });
  afterEach(() => {
    rmSync(akar, { recursive: true, force: true });
  });

  test("salinan awal bersih", () => {
    expect(periksa()).toEqual([]);
  });

  test("korporat.css berubah tanpa penanda diperbarui: GAGAL; --perbarui memberi URL baru", () => {
    const sebelum = nilai(baca("ruang-sehat-korporat", "login", "theme.properties"), "styles");
    appendFileSync(join(themes, "ruang-sehat-korporat", "login", "resources", "css", "korporat.css"), "\n.rs-baru { color: inherit; }\n");
    const galat = periksa();
    expect(galat).toHaveLength(1);
    expect(galat[0]).toMatch(
      /^infra\/keycloak\/themes\/ruang-sehat-korporat\/login\/theme\.properties: penanda versi css\/korporat\.css tidak sesuai isi berkas/,
    );
    expect(perbaruiVersiAset(themes, akar)).toEqual(["infra/keycloak/themes/ruang-sehat-korporat/login/theme.properties"]);
    expect(periksa()).toEqual([]);
    const sesudah = nilai(baca("ruang-sehat-korporat", "login", "theme.properties"), "styles");
    expect(sesudah).not.toBe(sebelum);
    // Hanya penanda korporat.css yang berubah; berkas lain mempertahankan URL (cache tetap berlaku).
    const beda = sesudah.split(" ").filter((x, i) => x !== sebelum.split(" ")[i]);
    expect(beda).toHaveLength(1);
    expect(beda[0]).toMatch(/^css\/korporat\.css\?v=[0-9a-f]{10}$/);
  });

  test("JS tema berubah: GAGAL", () => {
    appendFileSync(join(themes, "ruang-sehat-korporat", "login", "resources", "js", "rsKodeKotak.js"), "\n// ubah\n");
    expect(periksa()).toEqual([expect.stringMatching(/theme\.properties: penanda versi js\/rsKodeKotak\.js tidak sesuai/)]);
  });

  test("CSS induk (tokens.css) berubah: GAGAL di setiap tema yang memuatnya", () => {
    appendFileSync(join(themes, "ruang-sehat", "login", "resources", "css", "tokens.css"), "\n");
    const galat = periksa();
    expect(galat.map((g) => g.split("/")[3])).toEqual(["ruang-sehat-admin", "ruang-sehat-korporat", "ruang-sehat-pasien", "ruang-sehat"]);
    expect(galat.every((g) => g.includes("css/tokens.css"))).toBe(true);
  });

  test("font berubah: GAGAL di url() CSS; --perbarui berantai ke penanda CSS di theme.properties", () => {
    const font = join(themes, "ruang-sehat-korporat", "login", "resources", "fonts", "Alata-400.woff2");
    appendFileSync(font, Buffer.from([0]));
    expect(periksa()).toEqual([expect.stringMatching(/korporat\.css: penanda versi fonts\/Alata-400\.woff2 tidak sesuai/)]);
    const sebelum = nilai(baca("ruang-sehat-korporat", "login", "theme.properties"), "styles");
    expect(perbaruiVersiAset(themes, akar)).toEqual([
      "infra/keycloak/themes/ruang-sehat-korporat/login/resources/css/korporat.css",
      "infra/keycloak/themes/ruang-sehat-korporat/login/theme.properties",
    ]);
    expect(periksa()).toEqual([]);
    expect(nilai(baca("ruang-sehat-korporat", "login", "theme.properties"), "styles")).not.toBe(sebelum);
  });

  test("gambar berubah: GAGAL di templat; rujukan gambar di daftar literal login.ftl ikut diperiksa", () => {
    appendFileSync(join(themes, "ruang-sehat-korporat", "login", "resources", "img", "manfaat-peserta.svg"), "\n");
    expect(periksa()).toEqual([expect.stringMatching(/login\.ftl: penanda versi img\/manfaat-peserta\.svg tidak sesuai/)]);
  });

  test("rujukan berkas repo tanpa penanda: GAGAL", () => {
    const p = ["ruang-sehat-admin", "login", "theme.properties"];
    tulis(baca(...p).replace(/js\/rsKodeAngka\.js\?v=[0-9a-f]+/, "js/rsKodeAngka.js"), ...p);
    expect(periksa()).toEqual([expect.stringMatching(/js\/rsKodeAngka\.js tanpa penanda versi; seharusnya js\/rsKodeAngka\.js\?v=[0-9a-f]{10}$/)]);
  });

  test("penanda pada berkas bawaan Keycloak atau salah ketik: GAGAL", () => {
    const p = ["ruang-sehat", "login", "theme.properties"];
    tulis(baca(...p).replace("styles=css/styles.css ", "styles=css/styles.css?v=0123456789 "), ...p);
    expect(periksa()).toEqual([expect.stringMatching(/css\/styles\.css tidak ada di resources\/ tema repo .*hapus \?v=/)]);
  });

  test("penanda bukan 10 heksadesimal: GAGAL", () => {
    const p = ["ruang-sehat-korporat", "login", "theme.properties"];
    tulis(baca(...p).replace(/(rsFotoPanel=img\/tim-hr\.webp\?v=)[0-9a-f]+/, "$1latest"), ...p);
    expect(periksa()).toEqual([expect.stringMatching(/penanda versi img\/tim-hr\.webp tidak sesuai isi berkas: img\/tim-hr\.webp\?v=latest ->/)]);
  });

  test("potongan path bersyarat setelah ${url.resourcesPath}/: GAGAL dan tidak diperbaiki otomatis", () => {
    const p = ["ruang-sehat-korporat", "login", "template.ftl"];
    tulis(baca(...p).replace(/\$\{url\.resourcesPath\}\/img\/logo-putih\.svg\?v=[0-9a-f]+/, "${url.resourcesPath}/img/<#if x>a<#else>b</#if>.svg"), ...p);
    expect(periksa()).toEqual([expect.stringMatching(/template\.ftl: setelah \$\{url\.resourcesPath\}\/ hanya boleh path literal/)]);
    expect(() => perbaruiVersiAset(themes, akar)).toThrow(/hanya boleh path literal/);
  });

  test("tema turunan menimpa berkas yang dirujuk templat induk dengan isi lain: konflik", () => {
    const anak = join(themes, "anak-uji", "login");
    mkdirSync(join(anak, "resources", "img"), { recursive: true });
    writeFileSync(join(anak, "theme.properties"), "parent=ruang-sehat-admin\n");
    writeFileSync(join(anak, "resources", "img", "logo.svg"), "<svg/>");
    expect(periksa()).toEqual([expect.stringMatching(/ruang-sehat-admin\/login\/template\.ftl: konflik: img\/logo\.svg tersaji dengan isi berbeda per tema/)]);
    expect(() => perbaruiVersiAset(themes, akar)).toThrow(/konflik/);
  });

  test("komentar tidak dihitung sebagai rujukan", () => {
    const p = ["ruang-sehat-korporat", "login", "rs-kode.ftl"];
    expect(baca(...p)).toMatch(/<#--[\s\S]*js\/rsKodeKotak\.js[\s\S]*-->/);
    expect(periksa()).toEqual([]);
  });
});
