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

test.describe.configure({ mode: "serial" });

interface Perusahaan {
  readonly data: DataPerusahaan;
  readonly hr: Akun;
}

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let konten: Akun;
let verifikator: Akun;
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

/** Anotasi: berapa kali layar "Aktivasi akun belum selesai" tampil pada login pertama HR (TD-196, bukan kegagalan). */
function catatLayarTunggu(n: number): void {
  test.info().annotations.push({ type: "layar-aktivasi-belum-selesai", description: String(n) });
  process.stdout.write(`layar "Aktivasi akun belum selesai" pada login pertama: ${String(n)} kali\n`);
}

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("E2E-1: Admin Konten menayangkan halaman Untuk Perusahaan; situs menampilkannya tanpa cookie (US-1101 AC1-AC2, US-1801 AC1, AC3, AC5, US-1802 AC1)", async ({ browser }) => {
  konten = (await buatAdmin("konten", ["content"])).akun;
  verifikator = (await buatAdmin("verifikator", ["verifier"])).akun;

  // Sebelum ada versi tayang: halaman tetap menjawab 404 (US-1801 AC3).
  const situs = await konteksBaru(browser);
  const sebelum = await situs.goto(`${E2E.situs()}/untuk-perusahaan`);
  expect(sebelum?.status()).toBe(404);

  const bo = await konteksBaru(browser);
  await masuk(bo, E2E.backoffice(), konten);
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
  // sedangkan web korporat uji berupa http: bentuk tautan diperiksa, formulir dibuka langsung di origin uji.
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
  await masuk(bo, E2E.backoffice(), konten);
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

test("E2E-3: pendaftaran perusahaan A sampai Menunggu verifikasi (US-1901 AC1-AC2, AC6, US-1903 AC1, US-1904 AC1)", async ({ browser }) => {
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

test("E2E-4: Verifikator menolak, HR mengoreksi dan mengajukan ulang, Verifikator menyetujui (US-1902 AC1-AC3)", async ({ browser }) => {
  const v = await konteksBaru(browser, true);
  await masuk(v, E2E.backoffice(), verifikator);
  await v.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await v.getByRole("button", { name: `Buka pengajuan ${perusahaanA.data.namaBadan}` }).click();
  const detail = v.getByRole("region", { name: "Detail perusahaan" });
  await expect(detail.getByTestId("npwp-lengkap")).toHaveText(perusahaanA.data.npwp);
  // Membuka dokumen dicatat (E-05).
  await detail.getByRole("button", { name: "Buka Dokumen NIB" }).click();
  await detail.getByLabel("Alasan penolakan").selectOption({ index: 1 });
  const alasan = (await detail.getByLabel("Alasan penolakan").locator("option:checked").innerText()).trim();
  await detail.getByRole("button", { name: "Tolak" }).click();
  await expect(v.getByText("Pengajuan ditolak. HR melihat alasannya dan dapat memperbaiki lalu mengajukan ulang.")).toBeVisible();
  await expect(v.getByRole("button", { name: `Buka pengajuan ${perusahaanA.data.namaBadan}` })).toBeHidden();

  // HR melihat alasan, mengganti dokumen, mengoreksi alamat, lalu mengajukan ulang.
  const hr = await konteksBaru(browser, true);
  await masuk(hr, E2E.korporat(), perusahaanA.hr);
  expect(await statusVerifikasi(hr)).toContain("Ditolak");
  await expect(hr.getByTestId("alasan-tolak")).toHaveText(alasan);
  await unggahDokumen(hr, "Dokumen NIB", 200);
  await hr.getByRole("button", { name: "Ajukan ulang" }).click();
  await expect(hr.getByText(/Pengajuan ulang terkirim|dikoreksi dan pengajuan ulang terkirim/)).toBeVisible();
  expect(await statusVerifikasi(hr)).toContain("Menunggu verifikasi");

  await v.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await v.getByRole("button", { name: `Buka pengajuan ${perusahaanA.data.namaBadan}` }).click();
  await detail.getByRole("button", { name: "Setujui" }).click();
  await expect(v.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();

  await hr.goto(`${E2E.korporat()}/kelola-hr`);
  await expect(hr.getByRole("heading", { level: 1, name: "Tim HR" })).toBeVisible();
});

test("E2E-5: HR A mengundang HR kedua; HR kedua menonaktifkan HR pertama; HR terakhir tidak dapat dinonaktifkan (US-1904 AC2, AC5)", async ({ browser }) => {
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

  // Sesi HR pertama ditolak pada permintaan berikutnya.
  const r = await bff(hr1, "GET", "/v1/corporate/members");
  expect([401, 403]).toContain(r.status);

  // HR terakhir yang aktif (diri sendiri) tidak dapat dinonaktifkan: UI tidak menawarkan, API menolak.
  await hr2.reload();
  await expect(tabel.getByRole("row", { name: new RegExp(hrKeduaA.email) })).toContainText("Tidak dapat menonaktifkan akun sendiri");
  const daftar = await bff(hr2, "GET", "/v1/corporate/members");
  expect(daftar.status).toBe(200);
  const anggota = (JSON.parse(daftar.teks) as { data: { items?: { corporate_member_id: string; is_self: boolean }[] } | { corporate_member_id: string; is_self: boolean }[] }).data;
  const butir = Array.isArray(anggota) ? anggota : (anggota.items ?? []);
  const diri = butir.find((a) => a.is_self);
  expect(diri).toBeDefined();
  const tolak = await bff(hr2, "POST", `/v1/corporate/members/${diri?.corporate_member_id ?? ""}/deactivate`);
  expect(tolak.status).toBeGreaterThanOrEqual(400);
  expect(tolak.status).toBeLessThan(500);
});

test("E2E-6: isolasi perusahaan A dan B; token korporat ditolak di backoffice (US-1904 AC3, AC4, NFR-SEC-06)", async ({ browser }) => {
  const d = dataPerusahaan("B");
  perusahaanB = { data: d, hr: akunBaru(d.emailHr, passwordAcak()) };
  const b = await konteksBaru(browser, true);
  await b.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(b, d);
  await aktivasiDariEmail(b, perusahaanB.hr, emailTerpakai);
  catatLayarTunggu(await masukPertama(b, E2E.korporat(), perusahaanB.hr));
  await b.goto(`${E2E.korporat()}/verifikasi`);
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(b, label, 90 + i * 30);

  const v = await konteksBaru(browser, true);
  await masuk(v, E2E.backoffice(), verifikator);
  await v.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await v.getByRole("button", { name: `Buka pengajuan ${d.namaBadan}` }).click();
  const detail = v.getByRole("region", { name: "Detail perusahaan" });
  await detail.getByRole("button", { name: "Setujui" }).click();
  await expect(v.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();

  // HR A (yang masih aktif) mencoba anggota milik B: 404 tanpa membedakan keberadaan (NFR-SEC-06).
  const a2 = await konteksBaru(browser);
  await masuk(a2, E2E.korporat(), hrKeduaA);
  const anggotaB = JSON.parse((await bff(b, "GET", "/v1/corporate/members")).teks) as { data: unknown };
  const isiB = JSON.stringify(anggotaB.data);
  const idB = /"corporate_member_id":"([0-9a-f-]{36})"/.exec(isiB)?.[1];
  expect(idB).toBeDefined();
  const silang = await bff(a2, "POST", `/v1/corporate/members/${idB ?? ""}/deactivate`);
  expect(silang.status).toBe(404);
  const acak = await bff(a2, "POST", `/v1/corporate/members/${crypto.randomUUID()}/deactivate`);
  expect(acak.status).toBe(404);
  expect(silang.teks.replace(/"correlation_id":"[^"]*"/, "")).toBe(acak.teks.replace(/"correlation_id":"[^"]*"/, ""));
  const daftarA = (await bff(a2, "GET", "/v1/corporate/members")).teks;
  expect(daftarA).not.toContain(d.emailHr);
  expect(daftarA).not.toContain(idB ?? "-");
  const dokA = (await bff(a2, "GET", "/v1/corporate/documents")).teks;
  expect(dokA).not.toContain(d.namaBadan);
  expect(dokA).not.toContain(d.nib);
  // B tetap utuh setelah percobaan A.
  expect((await bff(b, "GET", "/v1/corporate/members")).teks).toContain(d.emailHr);

  // Sesi HR (realm korporat) tidak membuka backoffice: login admin tidak menerima akun korporat.
  const silangRealm = await konteksBaru(browser);
  await silangRealm.goto(`${E2E.backoffice()}/auth/login`);
  await isiLoginKeycloak(silangRealm, hrKeduaA);
  await expect(silangRealm.locator("#kc-login-error, #input-error, .kc-feedback-text, [role=alert]").first()).toBeVisible();
  expect(new URL(silangRealm.url()).origin).toBe(new URL(E2E.keycloak()).origin);
  // Tanpa sesi admin, API backoffice lewat BFF menjawab 401.
  const tanpaSesi = await silangRealm.request.get(`${E2E.backoffice()}/bff/backoffice/v1/corporate-verifications`);
  expect(tanpaSesi.status()).toBe(401);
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

  const ulang = await konteksBaru(browser);
  await ulang.goto(`${E2E.korporat()}/auth/login`);
  await isiLoginKeycloak(ulang, perusahaanB.hr);
  await jeda();
  await masukDenganKodePemulihan(ulang, perusahaanB.hr, kode ?? "", idKode);
  await expect(ulang.locator("#kc-recovery-code-login-form")).toBeVisible();
  expect(new URL(ulang.url()).origin).toBe(new URL(E2E.keycloak()).origin);
});

test("E2E-8 (isi): event audit kedua tenant tercatat tanpa password, kode faktor kedua, nomor WhatsApp, NPWP lengkap (QA-AUD-1, ADR-005)", async () => {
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
  const rahasia: string[] = [];
  for (const a of [konten, verifikator, perusahaanA.hr, perusahaanB.hr, hrKeduaA]) {
    rahasia.push(a.password, ...a.kodePemulihan);
    if (a.totpKunci !== null) rahasia.push(a.totpKunci);
    if (a.nomorWa !== null) rahasia.push(a.nomorWa, a.nomorWa.slice(1));
  }
  rahasia.push(E2E.kodeWa());
  rahasia.push(perusahaanA.data.npwp, perusahaanB.data.npwp);
  // Pencarian di sisi database; nilai yang dicari tidak dicetak bila gagal (hanya jumlah).
  for (const [i, s] of rahasia.entries()) {
    const n = sql(E2E.dbAudit(), "SELECT count(*) FROM audit.audit_event e WHERE strpos(row_to_json(e)::text, :'cari') > 0", { cari: s });
    expect(Number(n), `nilai rahasia ke-${String(i)} muncul di audit`).toBe(0);
  }
});
