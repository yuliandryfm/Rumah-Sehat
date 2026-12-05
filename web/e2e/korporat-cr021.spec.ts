// F1-T110: uji ujung ke ujung CR-021 Fase 1 di peramban sungguhan (docs/fase-1-qa-cr021.md §5, E2E-1 s.d. E2E-8).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh` (Keycloak, relay email, backend, BFF, dan situs nyata;
// KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Skenario berurutan dan berbagi keadaan (perusahaan A
// dan B, akun HR, Verifikator), sehingga satu kegagalan menghentikan skenario sesudahnya.
//
// Faktor kedua realm korporat: password + kode WhatsApp (A32-T6, TD-204, ADR-032), kode dari otp-relay pengirim
// `static` di stack sekali pakai; kode pemulihan hanya lewat "Coba cara lain" (US-1904 AC7). Realm admin (backoffice)
// tetap TOTP. Seluruh langkah faktor kedua hanya ada di lib/mfa.ts (TD-189). Akun HR berpindah ke aktif pada login
// pertama sesudah aktivasi (TD-192, KEPUTUSAN-829).
//
// Setiap judul hanya menyebut hal yang benar-benar diperiksa di sini. Klaim set minimal §5 yang tidak dapat diuji dari
// peramban (token korporat langsung ke API backoffice dan pasien, HR aktif terakhir 3105, URL unduh sebagai kapabilitas,
// idle 30 menit, jadwal dan arsip CMS, dan lainnya) tercatat di daftar "bukan ujung ke ujung" TD-191 beserta test unit
// atau integrasi yang menutupnya (KEPUTUSAN-974).
//
// Data sintetis saja (domain `uji.invalid`, NIB/NPWP acak). Password, kode TOTP, kode pemulihan, dan token tidak pernah
// dicetak; jejak, video, dan tangkapan layar dimatikan (playwright.config.ts).

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import {
  LABEL_DOKUMEN,
  aktivasiDariEmail,
  angka,
  daftarPerusahaan,
  isiLoginKeycloak,
  jeda,
  masuk,
  masukPertama,
  statusVerifikasi,
  unggahDokumen,
  type DataPerusahaan,
} from "./lib/alur.ts";
import { buatAdmin, emailAcak, idEksekusi, passwordAcak, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru, masukDenganKodePemulihan, type Akun } from "./lib/mfa.ts";
import { RC } from "../packages/api-client/src/amplop.ts";

test.describe.configure({ mode: "serial" });

interface Perusahaan {
  readonly data: DataPerusahaan;
  readonly hr: Akun;
}

interface Admin {
  readonly akun: Akun;
  readonly accountId: string;
}

interface Anggota {
  readonly corporate_member_id: string;
  readonly is_self: boolean;
  readonly status: string;
}

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let konten: Admin;
let verifikator: Admin;
let perusahaanA: Perusahaan;
let perusahaanB: Perusahaan;
let hrKeduaA: Akun;

/**
 * Konteks peramban baru (cookie, sesi Keycloak terpisah per aktor). `bypassCSP` hanya untuk konteks yang mengunggah
 * atau membuka dokumen: object storage uji berupa http, sedangkan CSP build produksi hanya mengizinkan origin unggah
 * https (KEPUTUSAN-821, TD-190).
 */
async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

function dataPerusahaan(huruf: string): DataPerusahaan {
  return {
    namaBadan: `PT Uji Sintetis ${huruf} ${angka(4)}`,
    nib: angka(13),
    npwp: angka(16),
    alamat: `Jl. Contoh Sintetis No. ${angka(2)}, Jakarta`,
    telepon: `021${angka(8)}`,
    namaHr: `HR Sintetis ${huruf}`,
    jabatan: "Manajer HR",
    emailHr: emailAcak(`hr-${huruf.toLowerCase()}`),
  };
}

/** Panggilan BFF dari halaman (cookie sesi + token CSRF sesi), seperti klien aplikasi. */
async function bff(page: Page, metode: "GET" | "POST", jalur: string, body?: unknown): Promise<{ status: number; teks: string }> {
  return page.evaluate(
    async ({ metode, jalur, body }) => {
      const sesi = (await (await fetch("/auth/session", { credentials: "same-origin" })).json()) as {
        data?: { csrf_token?: string };
        csrf_token?: string;
      };
      const csrf = sesi.data?.csrf_token ?? sesi.csrf_token ?? "";
      const r = await fetch(`/bff${jalur}`, {
        method: metode,
        credentials: "same-origin",
        headers: { "x-csrf-token": csrf, ...(body === undefined ? {} : { "content-type": "application/json" }) },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
      return { status: r.status, teks: await r.text() };
    },
    { metode, jalur, body },
  );
}

/** Status `GET /auth/session` BFF dari halaman (200 = sesi berlaku, 401 = tanpa sesi). */
async function statusSesi(page: Page): Promise<number> {
  return page.evaluate(async () => (await fetch("/auth/session", { credentials: "same-origin" })).status);
}

/** Badan jawaban tanpa ID korelasi (satu-satunya bagian yang boleh berbeda antara dua jawaban "identik"). */
function tanpaKorelasi(teks: string): string {
  return teks.replace(/"correlation_id":"[^"]*"/g, "");
}

/** Kode respons `metadata.rc` dari amplop galat (docs/05-response-codes.md). */
function rc(teks: string): string | undefined {
  try {
    return (JSON.parse(teks) as { metadata?: { rc?: string } }).metadata?.rc;
  } catch {
    return undefined;
  }
}

function daftarAnggota(teks: string): Anggota[] {
  const data = (JSON.parse(teks) as { data: { items?: Anggota[] } | Anggota[] }).data;
  return Array.isArray(data) ? data : (data.items ?? []);
}

/** Anotasi: berapa kali layar "Aktivasi akun belum selesai" tampil pada login pertama HR (TD-196, bukan kegagalan). */
function catatLayarTunggu(n: number): void {
  test.info().annotations.push({ type: "layar-aktivasi-belum-selesai", description: String(n) });
  process.stdout.write(`layar "Aktivasi akun belum selesai" pada login pertama: ${String(n)} kali\n`);
}

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

// Jadwal tayang dan arsip tidak dilewati di sini (tayang langsung lalu hapus): lihat TD-191.
test("E2E-1: Admin Konten menayangkan halaman Untuk Perusahaan; situs menampilkannya tanpa cookie, draf dan konten terhapus 404 (US-1101 AC1-AC2, US-1801 AC1, AC3, AC5, US-1802 AC1)", async ({ browser }) => {
  konten = await buatAdmin("konten", ["content"]);
  verifikator = await buatAdmin("verifikator", ["verifier"]);

  // Sebelum ada versi tayang: halaman tetap menjawab 404 (US-1801 AC3).
  const situs = await konteksBaru(browser);
  const sebelum = await situs.goto(`${E2E.situs()}/untuk-perusahaan`);
  expect(sebelum?.status()).toBe(404);

  const bo = await konteksBaru(browser);
  await masuk(bo, E2E.backoffice(), konten.akun);
  await bo.goto(`${E2E.backoffice()}/konten/baru`);
  const judul = `Layanan kesehatan karyawan ${angka(4)}`;
  const isi = `Ruang Sehat membantu HR mengatur pemeriksaan kesehatan karyawan. Kode uji ${angka(6)}.`;
  await bo.getByLabel("Judul").fill(judul);
  await bo.getByLabel("Jenis").selectOption({ label: "Halaman info" });
  await bo.getByLabel("Kanal").selectOption({ label: "Situs" });
  await bo.getByLabel("Halaman situs tujuan").selectOption({ label: "Untuk Perusahaan" });
  await bo.getByLabel("Isi (Markdown)").fill(isi);
  await bo.getByRole("button", { name: "Simpan draf" }).click();
  await bo.waitForURL(/\/konten\/[0-9a-f-]{36}$/);

  // Draf belum tampil di situs (US-1801 AC3).
  expect((await situs.goto(`${E2E.situs()}/untuk-perusahaan`))?.status()).toBe(404);

  await bo.getByRole("button", { name: "Tayangkan" }).click();
  await bo.getByRole("alertdialog").getByRole("button", { name: "Tayangkan" }).click();
  await expect(bo.getByText("Konten ditayangkan.")).toBeVisible();

  const tayang = await situs.goto(`${E2E.situs()}/untuk-perusahaan`);
  expect(tayang?.status()).toBe(200);
  // Situs publik tanpa cookie (US-1801 AC5).
  expect(tayang?.headers()["set-cookie"]).toBeUndefined();
  await expect(situs.getByText(isi)).toBeVisible();
  expect(await situs.context().cookies()).toEqual([]);

  // Tombol "Daftarkan perusahaan" menuju formulir korporat (F1-T103). Situs produksi hanya merender tautan https,
  // sedangkan web korporat uji berupa http: hanya BENTUK tautan yang diperiksa, formulir dibuka langsung di origin uji
  // (TD-191).
  const tautan = situs.getByRole("link", { name: "Daftarkan perusahaan" });
  await expect(tautan).toHaveAttribute("href", new URL("/daftar", E2E.situsKorporatUrl()).href);
  await situs.goto(`${E2E.korporat()}/daftar`);
  await expect(situs.getByLabel("Nama badan usaha")).toBeVisible();

  // Konten tayang dihapus (dengan alasan): halaman kembali 404 (US-1801 AC3). Arsip hanya untuk draf/terjadwal.
  await bo.getByRole("button", { name: "Hapus" }).click();
  const dialogHapus = bo.getByRole("alertdialog");
  await dialogHapus.getByRole("textbox").fill("Uji E2E: konten sintetis ditarik dari situs.");
  await dialogHapus.getByRole("button", { name: "Hapus" }).click();
  await bo.waitForURL(`${E2E.backoffice()}/konten`);
  expect((await situs.goto(`${E2E.situs()}/untuk-perusahaan`))?.status()).toBe(404);
});

test("E2E-2: muatan XSS tidak tereksekusi di pratinjau dan ditolak saat disimpan (US-1802 AC6-AC8)", async ({ browser }) => {
  const bo = await konteksBaru(browser);
  let dialog = false;
  bo.on("dialog", (d) => {
    dialog = true;
    void d.dismiss();
  });
  await masuk(bo, E2E.backoffice(), konten.akun);
  await bo.goto(`${E2E.backoffice()}/konten/baru`);
  await bo.getByLabel("Judul").fill(`Uji XSS ${angka(4)}`);
  await bo.getByLabel("Jenis").selectOption({ label: "Artikel" });
  await bo.getByLabel("Kanal").selectOption({ label: "Situs" });
  const muatan = [
    "<script>window.__xss = 1; alert(1)</script>",
    "[klik](javascript:alert(1))",
    '<iframe src="https://example.com"></iframe>',
    '<img src=x onerror="alert(1)">',
  ].join("\n\n");
  await bo.getByLabel("Isi (Markdown)").fill(muatan);

  // Pratinjau terisolasi: iframe sandbox tanpa allow-same-origin, tidak ada skrip yang berjalan.
  const iframe = bo.locator('iframe[title="Pratinjau konten"]');
  await expect(iframe).toBeVisible();
  const sandbox = (await iframe.getAttribute("sandbox")) ?? "";
  expect(sandbox.split(/\s+/)).not.toContain("allow-same-origin");
  expect(sandbox.split(/\s+/)).not.toContain("allow-scripts");
  await jeda(1_000);
  expect(dialog).toBe(false);
  expect(await bo.evaluate(() => (window as unknown as { __xss?: number }).__xss)).toBeUndefined();

  // Disimpan: backend menolak per baris tanpa menggemakan isi berbahaya (M-40); tidak ada draf yang terbuat.
  await bo.getByRole("button", { name: "Simpan draf" }).click();
  await expect(bo.getByText(/HTML mentah tidak diizinkan \(baris \d+\)/).first()).toBeVisible();
  await expect(bo.getByText(/tautan harus berskema https, mailto, atau relatif/).first()).toBeVisible();
  expect(bo.url()).toMatch(/\/konten\/baru$/);
  expect(await bo.locator("body").innerText()).not.toContain("<script>");
  expect(dialog).toBe(false);
});

test("E2E-3: pendaftaran perusahaan A sampai Menunggu verifikasi (US-1901 AC1-AC2, AC6, US-1904 AC1)", async ({ browser }) => {
  const d = dataPerusahaan("A");
  perusahaanA = { data: d, hr: akunBaru(d.emailHr, passwordAcak()) };
  const p = await konteksBaru(browser, true);
  await p.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(p, d);

  // Email aktivasi lewat relay ADR-026: verifikasi email, password, nomor WhatsApp + kode, kode pemulihan.
  await aktivasiDariEmail(p, perusahaanA.hr, emailTerpakai);
  expect(perusahaanA.hr.nomorWa).not.toBeNull();
  expect(perusahaanA.hr.totpKunci).toBeNull();
  expect(perusahaanA.hr.kodePemulihan.length).toBeGreaterThan(1);

  catatLayarTunggu(await masukPertama(p, E2E.korporat(), perusahaanA.hr));
  await p.goto(`${E2E.korporat()}/verifikasi`);
  expect(await statusVerifikasi(p)).toContain("Menunggu verifikasi");
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(p, label, 40 + i * 50);
  await expect(p.getByText("Dokumen sedang diperiksa")).toBeVisible();
});

test("E2E-4: Verifikator membuka dokumen lalu menolak; HR melihat alasan, mengganti dokumen, mengoreksi alamat, mengajukan ulang; Verifikator menyetujui; HR melihat Aktif (US-1902 AC1-AC3)", async ({ browser }) => {
  const v = await konteksBaru(browser, true);
  await masuk(v, E2E.backoffice(), verifikator.akun);
  await v.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await v.getByRole("button", { name: `Buka pengajuan ${perusahaanA.data.namaBadan}` }).click();
  const detail = v.getByRole("region", { name: "Detail perusahaan" });
  await expect(detail.getByTestId("npwp-lengkap")).toHaveText(perusahaanA.data.npwp);
  // Membuka dokumen: URL berumur pendek terbit dan berkasnya benar-benar dimuat dari object storage. Event E-05
  // pembukaan detail dan pembukaan berkas (aktor Verifikator, tenant A) diperiksa isinya di E2E-8.
  const urlDokumen = v.waitForResponse(
    (r) => r.request().method() === "POST" && r.url().includes("/documents/nib/download-url"),
  );
  await detail.getByRole("button", { name: "Buka Dokumen NIB" }).click();
  expect((await urlDokumen).status()).toBe(200);
  const foto = v.getByRole("img", { name: "Dokumen NIB pengajuan" });
  await expect(foto).toBeVisible();
  await expect.poll(() => foto.evaluate((el) => (el as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);

  await detail.getByLabel("Alasan penolakan").selectOption({ index: 1 });
  const alasan = (await detail.getByLabel("Alasan penolakan").locator("option:checked").innerText()).trim();
  await detail.getByRole("button", { name: "Tolak" }).click();
  await expect(v.getByText("Pengajuan ditolak. HR melihat alasannya dan dapat memperbaiki lalu mengajukan ulang.")).toBeVisible();
  await expect(v.getByRole("button", { name: `Buka pengajuan ${perusahaanA.data.namaBadan}` })).toBeHidden();

  // HR melihat alasan, mengganti dokumen NIB, mengoreksi alamat kantor (CR-036), lalu mengajukan ulang dalam satu aksi.
  const hr = await konteksBaru(browser, true);
  await masuk(hr, E2E.korporat(), perusahaanA.hr);
  expect(await statusVerifikasi(hr)).toContain("Ditolak");
  await expect(hr.getByTestId("alasan-tolak")).toHaveText(alasan);
  await unggahDokumen(hr, "Dokumen NIB", 200);
  const alamatBaru = `Jl. Koreksi Sintetis No. ${angka(3)}, Jakarta`;
  await hr.getByRole("group", { name: "Koreksi data perusahaan" }).getByLabel("Alamat kantor").fill(alamatBaru);
  await hr.getByRole("button", { name: "Ajukan ulang" }).click();
  await expect(
    hr.getByText("Data perusahaan dikoreksi dan pengajuan ulang terkirim. Status perusahaan kembali Menunggu verifikasi."),
  ).toBeVisible();
  expect(await statusVerifikasi(hr)).toContain("Menunggu verifikasi");
  await expect(hr.locator(".kp-profil")).toContainText(alamatBaru);

  // Verifikator melihat pengajuan ulang dengan penanda koreksi alamat (CR-040), lalu menyetujui.
  await v.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await v.getByRole("button", { name: `Buka pengajuan ${perusahaanA.data.namaBadan}` }).click();
  await expect(v.getByTestId("koreksi-office_address")).toBeVisible();
  await expect(detail).toContainText(alamatBaru);
  await detail.getByRole("button", { name: "Setujui" }).click();
  await expect(v.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();

  // HR melihat Aktif: kotak "sudah terverifikasi" hanya dirender untuk perusahaan berstatus Aktif dari jawaban API.
  await hr.goto(`${E2E.korporat()}/verifikasi`);
  await expect(hr.getByText("Perusahaan Anda sudah terverifikasi", { exact: true })).toBeVisible();
  await expect(hr.locator(".kp-baris-status")).toHaveCount(0);
});

test("E2E-5: HR A mengundang HR kedua; HR kedua menonaktifkan HR pertama dan sesi HR pertama berakhir; HR aktif satu-satunya tidak dapat menonaktifkan dirinya, 409 rc 3101 tanpa efek (US-1904 AC2, AC5)", async ({ browser }) => {
  const hr1 = await konteksBaru(browser);
  await masuk(hr1, E2E.korporat(), perusahaanA.hr);
  await hr1.goto(`${E2E.korporat()}/kelola-hr`);
  hrKeduaA = akunBaru(emailAcak("hr-a2"), passwordAcak());
  await hr1.getByRole("button", { name: "Undang HR" }).click();
  await hr1.getByLabel("Email HR yang diundang").fill(hrKeduaA.email);
  await hr1.getByRole("button", { name: "Kirim undangan" }).click();
  await expect(hr1.locator(".rs-alert__title", { hasText: "Undangan diproses" })).toBeVisible();

  const hr2 = await konteksBaru(browser);
  await aktivasiDariEmail(hr2, hrKeduaA, emailTerpakai);
  catatLayarTunggu(await masukPertama(hr2, E2E.korporat(), hrKeduaA));
  await hr2.goto(`${E2E.korporat()}/kelola-hr`);
  const tabel = hr2.getByRole("table");
  await expect(tabel.getByRole("row", { name: new RegExp(perusahaanA.data.emailHr) })).toBeVisible();
  await expect(tabel.getByRole("row", { name: new RegExp(hrKeduaA.email) })).toContainText("(Anda)");

  await hr2.getByRole("button", { name: `Nonaktifkan ${perusahaanA.data.namaHr}` }).click();
  await hr2.getByRole("group", { name: /^Nonaktifkan / }).getByRole("button", { name: "Nonaktifkan" }).click();
  await expect(hr2.locator(".rs-alert__title", { hasText: "Berhasil" })).toBeVisible();

  // Sesi HR pertama ditolak pada permintaan berikutnya (401, akun nonaktif) dan BFF mengakhiri sesinya.
  const r = await bff(hr1, "GET", "/v1/corporate/members");
  expect(r.status).toBe(401);
  expect(await statusSesi(hr1)).toBe(401);

  // HR kedua kini HR aktif satu-satunya: UI tidak menawarkan menonaktifkan diri sendiri, API menolak 409 rc 3101
  // (penolakan diri sendiri didahulukan; kode HR aktif terakhir 3105 tidak terjangkau lewat endpoint ini, TD-191).
  await hr2.reload();
  await expect(tabel.getByRole("row", { name: new RegExp(hrKeduaA.email) })).toContainText("Tidak dapat menonaktifkan akun sendiri");
  const daftar = await bff(hr2, "GET", "/v1/corporate/members");
  expect(daftar.status).toBe(200);
  const anggota = daftarAnggota(daftar.teks);
  expect(anggota.filter((a) => a.status === "active")).toHaveLength(1);
  const diri = anggota.find((a) => a.is_self);
  expect(diri?.status).toBe("active");
  const tolak = await bff(hr2, "POST", `/v1/corporate/members/${diri?.corporate_member_id ?? ""}/deactivate`);
  expect(tolak.status).toBe(409);
  expect(rc(tolak.teks)).toBe(RC.aksiAkunSendiri);
  // Tanpa efek: HR kedua tetap aktif dan sesinya tetap berlaku.
  const sesudah = await bff(hr2, "GET", "/v1/corporate/members");
  expect(sesudah.status).toBe(200);
  expect(daftarAnggota(sesudah.teks).find((a) => a.is_self)?.status).toBe("active");
});

test("E2E-6: isolasi A dan B lewat BFF (anggota, ID dokumen, URL unduh), namespace kanal lain tertutup bagi sesi korporat, akun korporat ditolak login backoffice (US-1904 AC3, AC4, NFR-SEC-06)", async ({ browser }) => {
  const d = dataPerusahaan("B");
  perusahaanB = { data: d, hr: akunBaru(d.emailHr, passwordAcak()) };
  const b = await konteksBaru(browser, true);
  await b.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(b, d);
  await aktivasiDariEmail(b, perusahaanB.hr, emailTerpakai);
  catatLayarTunggu(await masukPertama(b, E2E.korporat(), perusahaanB.hr));
  await b.goto(`${E2E.korporat()}/verifikasi`);
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(b, label, 90 + i * 30);

  // B (Menunggu verifikasi) membaca ringkasan dokumennya: hanya data B, tanpa data A.
  const ringkasB = await bff(b, "GET", "/v1/corporate/documents");
  expect(ringkasB.status).toBe(200);
  expect(ringkasB.teks).toContain(d.nib);
  expect(ringkasB.teks).not.toContain(perusahaanA.data.nib);
  expect(ringkasB.teks).not.toContain(perusahaanA.data.namaBadan);
  // URL unduh dokumen NIB milik B (diterbitkan untuk B sendiri) dan ID dokumen serta ID perusahaan B. API HR tidak
  // pernah mengembalikan ID dokumen, jadi ID diambil lewat fixture SQL (superuser database uji, hanya pembacaan ID).
  const unduhB = await bff(b, "POST", "/v1/corporate/document-download-urls", { document_kind: "nib" });
  expect(unduhB.status).toBe(200);
  const urlB = new URL((JSON.parse(unduhB.teks) as { data: { url: string } }).data.url);
  const idB = sql(
    E2E.dbSuperuser(),
    `SELECT c.id::text || ' ' || d.id::text FROM app.corporate_client c
       JOIN app.corporate_client_document d ON d.corporate_client_id = c.id AND d.deleted_at IS NULL
      WHERE c.nib = :'nib' AND c.deleted_at IS NULL AND d.document_kind = 'nib'`,
    { nib: d.nib },
  ).split(" ");
  const [idPerusahaanB = "", idDokumenB = ""] = idB;
  expect(idB).toHaveLength(2);
  expect(idPerusahaanB).toMatch(/^[0-9a-f-]{36}$/);
  expect(idDokumenB).toMatch(/^[0-9a-f-]{36}$/);

  // HR A (yang masih aktif) mencoba objek milik B lewat BFF A. Setiap percobaan dibandingkan dengan percobaan sama
  // memakai ID acak yang tidak ada: jawaban identik (selain ID korelasi), tanpa membedakan keberadaan (NFR-SEC-06).
  const a2 = await konteksBaru(browser);
  await masuk(a2, E2E.korporat(), hrKeduaA);
  // B masih Menunggu verifikasi (daftar anggota hanya untuk perusahaan Aktif): ID anggota HR B lewat fixture SQL.
  const idAnggotaB = sql(
    E2E.dbSuperuser(),
    "SELECT id::text FROM app.corporate_member WHERE corporate_client_id = :'id' AND deleted_at IS NULL",
    { id: idPerusahaanB },
  );
  expect(idAnggotaB).toMatch(/^[0-9a-f-]{36}$/);
  const acak = crypto.randomUUID();
  const kunciAcak = urlB.pathname.replace(/[^/]+$/, crypto.randomUUID());
  const percobaan: { nama: string; metode: "GET" | "POST"; b: string; acak: string; badanB?: unknown; badanAcak?: unknown }[] = [
    { nama: "nonaktifkan anggota B", metode: "POST", b: `/v1/corporate/members/${idAnggotaB}/deactivate`, acak: `/v1/corporate/members/${acak}/deactivate` },
    { nama: "dokumen B per ID", metode: "GET", b: `/v1/corporate/documents/${idDokumenB}`, acak: `/v1/corporate/documents/${acak}` },
    { nama: "URL unduh dokumen B per ID (GET)", metode: "GET", b: `/v1/corporate/document-download-urls/${idDokumenB}`, acak: `/v1/corporate/document-download-urls/${acak}` },
    { nama: "URL unduh dokumen B per ID (POST)", metode: "POST", b: `/v1/corporate/document-download-urls/${idDokumenB}`, acak: `/v1/corporate/document-download-urls/${acak}`, badanB: { document_kind: "nib" }, badanAcak: { document_kind: "nib" } },
    { nama: "URL unduh dokumen B lewat jalur Verifikator", metode: "POST", b: `/backoffice/v1/corporate-verifications/${idPerusahaanB}/documents/nib/download-url`, acak: `/backoffice/v1/corporate-verifications/${acak}/documents/nib/download-url` },
    { nama: "objek URL unduh B lewat BFF", metode: "GET", b: urlB.pathname, acak: kunciAcak },
  ];
  for (const c of percobaan) {
    const rB = await bff(a2, c.metode, c.b, c.badanB);
    const rAcak = await bff(a2, c.metode, c.acak, c.badanAcak);
    expect(rB.status, c.nama).toBe(404);
    expect(rAcak.status, c.nama).toBe(404);
    expect(tanpaKorelasi(rB.teks), c.nama).toBe(tanpaKorelasi(rAcak.teks));
    expect(rB.teks, c.nama).not.toContain(d.nib);
  }
  // Endpoint URL unduh HR tidak menerima ID dokumen: ID dokumen B di badan permintaan tidak membuka berkas B dan
  // dijawab sama persis dengan ID acak (A sudah Aktif, jadi bukan URL).
  const badanB = await bff(a2, "POST", "/v1/corporate/document-download-urls", { document_kind: "nib", document_id: idDokumenB });
  const badanAcak = await bff(a2, "POST", "/v1/corporate/document-download-urls", { document_kind: "nib", document_id: acak });
  expect(badanB.status).not.toBe(200);
  expect(tanpaKorelasi(badanB.teks)).toBe(tanpaKorelasi(badanAcak.teks));
  // Daftar anggota dan ringkasan dokumen A tanpa data B (A sudah Aktif: ringkasan dokumen 409 rc 3112).
  const daftarA = (await bff(a2, "GET", "/v1/corporate/members")).teks;
  expect(daftarA).not.toContain(d.emailHr);
  expect(daftarA).not.toContain(idAnggotaB);
  const dokA = await bff(a2, "GET", "/v1/corporate/documents");
  expect(dokA.status).toBe(409);
  expect(rc(dokA.teks)).toBe(RC.dokumenTidakDapatDikelola);
  expect(dokA.teks).not.toContain(d.namaBadan);
  expect(dokA.teks).not.toContain(d.nib);

  // Sesi korporat A tidak dapat memakai namespace API kanal lain lewat BFF korporat (404). Token korporat langsung
  // ke API backoffice dan pasien tidak dapat diuji dari peramban (token tidak pernah sampai peramban), lihat TD-191.
  for (const jalur of [
    "/backoffice/v1/corporate-verifications",
    "/v1/backoffice/corporate-verifications",
    "/v1/patient/profile",
    "/v1/admin/accounts",
  ]) {
    expect((await bff(a2, "GET", jalur)).status, jalur).toBe(404);
  }

  // B tetap utuh setelah percobaan A (dokumen lengkap; anggota diperiksa sesudah persetujuan).
  const ringkasBSesudah = await bff(b, "GET", "/v1/corporate/documents");
  expect(ringkasBSesudah.status).toBe(200);
  expect((JSON.parse(ringkasBSesudah.teks) as { data: { complete: boolean } }).data.complete).toBe(true);

  const v = await konteksBaru(browser, true);
  await masuk(v, E2E.backoffice(), verifikator.akun);
  await v.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await v.getByRole("button", { name: `Buka pengajuan ${d.namaBadan}` }).click();
  const detail = v.getByRole("region", { name: "Detail perusahaan" });
  await detail.getByRole("button", { name: "Setujui" }).click();
  await expect(v.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();
  // Sesudah Aktif: HR B melihat dirinya sebagai anggota aktif dengan ID yang sama dengan yang dicoba A.
  const anggotaB = daftarAnggota((await bff(b, "GET", "/v1/corporate/members")).teks);
  expect(anggotaB.find((x) => x.is_self)?.corporate_member_id).toBe(idAnggotaB);
  expect(anggotaB.find((x) => x.is_self)?.status).toBe("active");

  // Akun HR (realm korporat) tidak dapat masuk ke backoffice: realm admin tidak mengenal akun korporat.
  const silangRealm = await konteksBaru(browser);
  await silangRealm.goto(`${E2E.backoffice()}/auth/login`);
  await isiLoginKeycloak(silangRealm, hrKeduaA);
  await expect(silangRealm.locator("#kc-login-error, #input-error, .kc-feedback-text, [role=alert]").first()).toBeVisible();
  expect(new URL(silangRealm.url()).origin).toBe(new URL(E2E.keycloak()).origin);
  expect((await silangRealm.request.get(`${E2E.backoffice()}/auth/session`)).status()).toBe(401);
});

test("E2E-7: masuk dengan kode pemulihan; kode yang sama ditolak pada pemakaian kedua (US-1904 AC6 porsi Fase 1, AC7)", async ({ browser }) => {
  expect(perusahaanB.hr.nomorWa).not.toBeNull();
  const kode = perusahaanB.hr.kodePemulihan[0];
  const idKode = await idEksekusi("korporat", "rs-browser-mfa", "auth-recovery-authn-code-form");
  expect(kode).toBeDefined();
  const p = await konteksBaru(browser);
  await p.goto(`${E2E.korporat()}/auth/login`);
  await isiLoginKeycloak(p, perusahaanB.hr);
  await jeda();
  await masukDenganKodePemulihan(p, perusahaanB.hr, kode ?? "", idKode);
  await p.waitForURL((u) => u.origin === new URL(E2E.korporat()).origin, { timeout: 30_000 });
  // Benar-benar masuk: sesi BFF berlaku dan halaman terautentikasi memuat data perusahaan B (Aktif) dari API.
  expect(await statusSesi(p)).toBe(200);
  await p.goto(`${E2E.korporat()}/verifikasi`);
  await expect(p.getByText("Perusahaan Anda sudah terverifikasi", { exact: true })).toBeVisible();

  const ulang = await konteksBaru(browser);
  await ulang.goto(`${E2E.korporat()}/auth/login`);
  await isiLoginKeycloak(ulang, perusahaanB.hr);
  await jeda();
  await masukDenganKodePemulihan(ulang, perusahaanB.hr, kode ?? "", idKode);
  await ulang.waitForLoadState("load");
  // Kode yang sudah dipakai ditolak dengan pesan galat Keycloak, tetap di formulir kode pemulihan, tanpa sesi BFF.
  await expect(ulang.getByText("Kode pemulihan tidak sesuai.").first()).toBeVisible();
  await expect(ulang.locator("#kc-recovery-code-login-form")).toBeVisible();
  expect(new URL(ulang.url()).origin).toBe(new URL(E2E.keycloak()).origin);
  expect((await ulang.request.get(`${E2E.korporat()}/auth/session`)).status()).toBe(401);
});

test("E2E-8 (isi): E-05 Verifikator tercatat; event audit kedua tenant tanpa password, kode faktor kedua, nomor WhatsApp, NPWP lengkap (QA-AUD-1, ADR-005)", async () => {
  test.setTimeout(180_000);
  // Tunggu relay audit menghabiskan outbox; rantai diverifikasi `audit-verify` oleh skrip sesudah Playwright.
  let sisa = "?";
  for (let i = 0; i < 120 && sisa !== "0"; i++) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa !== "0") await jeda(1_000);
  }
  expect(sisa).toBe("0");

  const tenant = sql(E2E.dbAudit(), "SELECT count(DISTINCT tenant_id) FROM audit.audit_event WHERE tenant_id IS NOT NULL");
  expect(Number(tenant)).toBeGreaterThanOrEqual(2);

  // E-05 dari E2E-4: Verifikator membuka detail perusahaan A (dua kali: sebelum menolak dan sesudah pengajuan ulang)
  // dan membuka berkas dokumen NIB A, masing-masing berhasil, tenant A.
  const idA = sql(E2E.dbSuperuser(), "SELECT id::text FROM app.corporate_client WHERE nib = :'nib' AND deleted_at IS NULL", {
    nib: perusahaanA.data.nib,
  });
  expect(idA).toMatch(/^[0-9a-f-]{36}$/);
  const berkasA = sql(
    E2E.dbSuperuser(),
    "SELECT string_agg(stored_file_id::text, ',') FROM app.corporate_client_document WHERE corporate_client_id = :'id'",
    { id: idA },
  );
  expect(berkasA).not.toBe("");
  const bukaDetail = sql(
    E2E.dbAudit(),
    `SELECT count(*) FROM audit.audit_event
      WHERE event_code = 'e_05' AND action_name = 'corporate_detail_opened' AND outcome = 'success'
        AND actor_account_id = :'aktor' AND object_id = :'objek' AND tenant_id = :'objek'`,
    { aktor: verifikator.accountId, objek: idA },
  );
  expect(Number(bukaDetail)).toBeGreaterThanOrEqual(2);
  const bukaBerkas = sql(
    E2E.dbAudit(),
    `SELECT count(*) FROM audit.audit_event
      WHERE event_code = 'e_05' AND action_name = 'stored_file_opened' AND object_type = 'corporate_document_file'
        AND outcome = 'success' AND actor_account_id = :'aktor' AND tenant_id = :'tenant'
        AND object_id = ANY (string_to_array(:'berkas', ','))`,
    { aktor: verifikator.accountId, tenant: idA, berkas: berkasA },
  );
  expect(Number(bukaBerkas)).toBeGreaterThanOrEqual(1);

  // Nilai terlarang dicari di Node atas seluruh isi event (bukan argumen psql); bila gagal hanya nomor urut yang
  // dicetak, bukan nilainya. Nomor WhatsApp dicari dalam bentuk +62, 62, 08, dan tanpa awalan.
  expect(E2E.kodeWa()).toMatch(/[A-Z]/);
  const rahasia: string[] = [];
  for (const a of [konten.akun, verifikator.akun, perusahaanA.hr, perusahaanB.hr, hrKeduaA]) {
    rahasia.push(a.password, ...a.kodePemulihan);
    if (a.totpKunci !== null) rahasia.push(a.totpKunci);
    if (a.nomorWa !== null) rahasia.push(a.nomorWa, a.nomorWa.slice(1), `0${a.nomorWa.slice(3)}`, a.nomorWa.slice(3));
  }
  rahasia.push(E2E.kodeWa());
  rahasia.push(perusahaanA.data.npwp, perusahaanB.data.npwp);
  const isiAudit = sql(E2E.dbAudit(), "SELECT coalesce(string_agg(row_to_json(e)::text, E'\\n'), '') FROM audit.audit_event e");
  expect(isiAudit.length).toBeGreaterThan(0);
  for (const [i, s] of rahasia.entries()) {
    expect(s.length, `nilai rahasia ke-${String(i)} terlalu pendek untuk dicari`).toBeGreaterThanOrEqual(6);
    expect(isiAudit.includes(s), `nilai rahasia ke-${String(i)} muncul di audit`).toBe(false);
  }
});
