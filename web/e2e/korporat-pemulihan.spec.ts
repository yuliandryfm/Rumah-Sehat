// A32-T15 P10 (dan P11): uji ujung ke ujung pemulihan akses HR web di peramban sungguhan (rancangan
// `cadangan/review/a32t15-rancangan.md` §6 P10; ADR-032 butir 7.3; US-1904 AC8/AC9; KEPUTUSAN-1260 s.d. KEPUTUSAN-1263).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh` (stack sekali pakai yang sama dengan korporat-cr021.spec.ts;
// KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Flag CORPORATE_RECOVERY_ENABLED hidup hanya untuk
// proses `api`; worker tetap mati, jadi tidak ada eksekusi, email pemulihan, atau token pembatalan sungguhan (milik
// A32-T14/A32-T16). Host korporat di belakang Caddy dengan snippet `korporat-pemulihan-publik.caddy` production.
//
// Skenario berurutan dan berbagi keadaan (perusahaan, pemilik akun, rekan HR, tiga akun petugas), mode serial: satu
// kegagalan menghentikan skenario sesudahnya. Akun petugas dibuat lewat Admin REST Keycloak + SQL superuser uji (pola
// KEPUTUSAN-970, lib/fixture.ts): Layanan Pelanggan, Verifikator, dan satu akun dengan kedua sub-peran.
//
// Setiap judul hanya menyebut hal yang benar-benar diperiksa di sini (KEPUTUSAN-974). Rahasia uji (password, kode
// WhatsApp, kunci TOTP, kode pemulihan, URL database) hanya di memori proses test dan lingkungan proses, tidak pernah
// di argumen proses (KEPUTUSAN-976) dan tidak dicetak; jejak, video, dan tangkapan layar dimatikan.

import { randomBytes } from "node:crypto";
import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import {
  LABEL_DOKUMEN,
  aktivasiDariEmail,
  angka,
  dataPerusahaan,
  daftarPerusahaan,
  jeda,
  masuk,
  masukPertama,
  unggahDokumen,
  type DataPerusahaan,
} from "./lib/alur.ts";
import { bff, rc, statusSesi, tanpaKorelasi } from "./lib/bff.ts";
import { buatAdmin, emailAcak, passwordAcak, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru, masukUlang, type Akun } from "./lib/mfa.ts";
import {
  JALUR_PUBLIK_AJUKAN,
  JALUR_PUBLIK_BATAL,
  JALUR_REKAN,
  ajukanPublik,
  ambilPermintaan,
  barisPerusahaan,
  bukaDetail,
  bukaFormulirPublik,
  catatJ1,
  konfirmasiRekan,
  panelKonfirmasi,
  tabAntrean,
  tungguJawabanRekan,
  tungguPengajuan,
  type IsianPemulihan,
} from "./lib/pemulihan.ts";
import { RC } from "../packages/api-client/src/amplop.ts";

test.describe.configure({ mode: "serial" });

interface Admin {
  readonly akun: Akun;
  readonly accountId: string;
}

/** Jendela autentikasi ulang backend (REAUTH_WINDOW 5 menit, recovery_reauth.rs) ditambah selisih aman. */
const JENDELA_LOGIN_ULANG_MS = 5 * 60_000 + 30_000;
/** Pesan pemisahan tugas (`3117`, docs/05-response-codes.md; TEKS.pemisahanTugas backoffice). */
const PESAN_PEMISAHAN_TUGAS = "Permintaan ini tidak dapat Anda proses (pemisahan tugas)";

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let layanan: Admin;
let verifikator: Admin;
let ganda: Admin;
let perusahaan: DataPerusahaan;
let pemilik: Akun;
let rekan: Akun;
/** Halaman rekan HR yang tetap masuk sejak persiapan; `rekanMasukPada` = batas atas `auth_time` sesinya. */
let halamanRekan: Page;
let rekanMasukPada = 0;
let halamanLayanan: Page;
let halamanVerifikator: Page;
/** Isian pemohon permintaan pertama dan kedua (teks unik: dicari di audit pada skenario terakhir). */
const isianTercatat: IsianPemulihan[] = [];

/** Konteks peramban baru per aktor. `bypassCSP` hanya untuk unggah dokumen (object storage uji http, TD-190). */
async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

function isianPemohon(email: string): IsianPemulihan {
  return { email, nama: `Pemohon Sintetis ${angka(6)}`, keterangan: `Keterangan uji pemulihan ${angka(8)}` };
}

test.beforeAll(async ({ browser }) => {
  // Persiapan (bukan skenario): akun petugas, perusahaan Aktif dengan dua HR. Langkahnya diperiksa di korporat-cr021.
  test.setTimeout(900_000);
  layanan = await buatAdmin("layanan", ["customer_service"]);
  verifikator = await buatAdmin("verifikator-pemulihan", ["verifier"]);
  ganda = await buatAdmin("ganda", ["customer_service", "verifier"]);

  perusahaan = dataPerusahaan("R");
  pemilik = akunBaru(perusahaan.emailHr, passwordAcak());
  const p = await konteksBaru(browser, true);
  await p.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(p, perusahaan);
  await aktivasiDariEmail(p, pemilik, emailTerpakai);
  await masukPertama(p, E2E.korporat(), pemilik);
  await p.goto(`${E2E.korporat()}/verifikasi`);
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(p, label, 60 + i * 40);

  halamanVerifikator = await konteksBaru(browser);
  await masuk(halamanVerifikator, E2E.backoffice(), verifikator.akun);
  await halamanVerifikator.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await halamanVerifikator.getByRole("button", { name: `Buka pengajuan ${perusahaan.namaBadan}` }).click();
  await halamanVerifikator.getByRole("region", { name: "Detail perusahaan" }).getByRole("button", { name: "Setujui" }).click();
  await expect(halamanVerifikator.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();

  // Rekan HR diundang pemilik; keanggotaannya tercatat sebelum permintaan dibuat (syarat saksi J1, `[USER]` Q-06).
  rekan = akunBaru(emailAcak("hr-rekan"), passwordAcak());
  await p.goto(`${E2E.korporat()}/kelola-hr`);
  await p.getByRole("button", { name: "Undang rekan HR" }).click();
  await p.getByLabel("Email HR yang diundang").fill(rekan.email);
  await p.getByRole("button", { name: "Kirim undangan" }).click();
  await expect(p.locator(".rs-alert__title", { hasText: "Undangan diproses" })).toBeVisible();
  halamanRekan = await konteksBaru(browser);
  await aktivasiDariEmail(halamanRekan, rekan, emailTerpakai);
  await masukPertama(halamanRekan, E2E.korporat(), rekan);
  rekanMasukPada = Date.now();
  await p.context().close();
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("PA-1: halaman masuk Keycloak korporat menampilkan 'Tidak dapat masuk? Ajukan pemulihan akses' yang menuju /bantuan-akses web korporat dari konfigurasi (P11)", async ({ browser }) => {
  const p = await konteksBaru(browser);
  await p.goto(`${E2E.korporat()}/auth/login`);
  await p.waitForURL((u) => u.origin === new URL(E2E.keycloak()).origin);
  await expect(p.locator("#kc-form-login")).toBeVisible();
  await expect(p.locator("#kc-bantuan-akses-baris")).toHaveText("Tidak dapat masuk? Ajukan pemulihan akses");
  const tautan = p.locator("#kc-bantuan-akses");
  await expect(tautan).toHaveText("Ajukan pemulihan akses");
  await expect(tautan).toHaveAttribute("href", `${E2E.korporat()}/bantuan-akses`);
  await tautan.click();
  await p.waitForURL(`${E2E.korporat()}/bantuan-akses`);
  await expect(p.getByRole("heading", { level: 1, name: "Ajukan pemulihan akses akun HR" })).toBeVisible();
});

test("PA-2: formulir /bantuan-akses lewat Caddy diisi dan dikirim hanya dengan papan ketik; 202 dengan badan identik dan pesan sama untuk email terdaftar dan tidak terdaftar (ADR-032 7.3 Pengajuan, DG §7.4)", async ({ browser }) => {
  const p = await konteksBaru(browser);
  await bukaFormulirPublik(p);
  const isian = isianPemohon(pemilik.email);
  isianTercatat.push(isian);
  // Urutan Tab: tautan lewati, email, nama, grup radio alasan (radio pertama), keterangan, tombol kirim.
  await p.keyboard.press("Tab");
  await expect(p.getByRole("link", { name: "Lewati ke isi" })).toBeFocused();
  await p.keyboard.press("Tab");
  await expect(p.getByLabel("Email akun HR")).toBeFocused();
  await p.keyboard.type(isian.email);
  await p.keyboard.press("Tab");
  await expect(p.getByLabel("Nama lengkap")).toBeFocused();
  await p.keyboard.type(isian.nama);
  await p.keyboard.press("Tab");
  const radio = p.getByRole("radio", { name: "Nomor WhatsApp hilang" });
  await expect(radio).toBeFocused();
  await p.keyboard.press("Space");
  await expect(radio).toBeChecked();
  await p.keyboard.press("Tab");
  await expect(p.getByLabel("Keterangan (opsional)")).toBeFocused();
  await p.keyboard.type(isian.keterangan);
  await p.keyboard.press("Tab");
  await expect(p.getByRole("button", { name: "Kirim permintaan" })).toBeFocused();
  const jawabanTerdaftar = tungguPengajuan(p);
  await p.keyboard.press("Enter");
  const terdaftar = await jawabanTerdaftar;
  const judul = p.getByRole("heading", { level: 1, name: "Permintaan diterima" });
  await expect(judul).toBeVisible();
  await expect(judul).toBeFocused();
  const pesanTerdaftar = (await p.getByRole("region", { name: "Permintaan diterima" }).getByRole("status").innerText()).trim();

  const q = await konteksBaru(browser);
  const tidakTerdaftar = await ajukanPublik(q, isianPemohon(emailAcak("tidak-terdaftar")));
  const pesanTidakTerdaftar = (await q.getByRole("region", { name: "Permintaan diterima" }).getByRole("status").innerText()).trim();

  for (const r of [terdaftar, tidakTerdaftar]) {
    // Asal web korporat = Caddy (satu-satunya pendengar port itu), bukan port API.
    expect(new URL(r.url()).origin).toBe(E2E.korporat());
    expect(r.status()).toBe(202);
  }
  expect(tanpaKorelasi(await terdaftar.text())).toBe(tanpaKorelasi(await tidakTerdaftar.text()));
  expect(pesanTerdaftar).not.toBe("");
  expect(pesanTidakTerdaftar).toBe(pesanTerdaftar);
});

test("PA-3: GET ke dua rute pemulihan publik di host korporat dijawab 404 HTML Next.js, bukan amplop API, sedangkan POST rute batal sampai ke API (S-08)", async ({ browser }) => {
  const p = await konteksBaru(browser);
  for (const jalur of [JALUR_PUBLIK_AJUKAN, JALUR_PUBLIK_BATAL]) {
    const r = await p.request.get(`${E2E.korporat()}${jalur}`);
    expect(r.status(), jalur).toBe(404);
    expect(r.headers()["content-type"] ?? "", jalur).toContain("text/html");
    expect(rc(await r.text()), jalur).toBeUndefined();
  }
  // Pembanding: POST dengan token berformat sah tetapi tidak dikenal sampai ke API (amplop JSON 404 rc 3001).
  const post = await p.request.post(`${E2E.korporat()}${JALUR_PUBLIK_BATAL}`, {
    data: { token: randomBytes(32).toString("base64url") },
  });
  expect(post.status()).toBe(404);
  expect(post.headers()["content-type"] ?? "").toContain("json");
  expect(rc(await post.text())).toBe(RC.tidakDitemukan);
});

test("PA-4: halaman batal: URL tanpa fragmen dan token sesudah hidrasi, sesudah router.refresh, dan sesudah klik 'Bukan saya, batalkan'; token tidak ada di history.state atau penyimpanan peramban (TD-276)", async ({ browser }) => {
  const p = await konteksBaru(browser);
  // Token berformat sah (43 karakter base64url) yang tidak dikenal server: tanpa email pemulihan (worker mati).
  const token = randomBytes(32).toString("base64url");
  expect(token).toMatch(/^[A-Za-z0-9_-]{43}$/);
  const harap = `${E2E.korporat()}/bantuan-akses/batal`;
  const periksaBersih = async (tahap: string): Promise<void> => {
    const keadaan = await p.evaluate(() => {
      const isi = (s: Storage): string[] => Array.from({ length: s.length }, (_, i) => `${s.key(i) ?? ""}=${s.getItem(s.key(i) ?? "") ?? ""}`);
      return {
        href: window.location.href,
        state: JSON.stringify(window.history.state ?? null),
        simpan: [...isi(window.localStorage), ...isi(window.sessionStorage)].join("\n"),
      };
    });
    expect(keadaan.href, tahap).toBe(harap);
    expect(keadaan.state.includes(token), `${tahap}: history.state`).toBe(false);
    expect(keadaan.simpan.includes(token), `${tahap}: penyimpanan`).toBe(false);
  };
  /** router.refresh lewat instance router App Router Next.js (`window.next.router`, app-router-instance.js 16.4.6). */
  const segarkanRouter = async (): Promise<void> => {
    expect(await p.evaluate(() => typeof (window as { next?: { router?: { refresh?: unknown } } }).next?.router?.refresh)).toBe("function");
    const rsc = p.waitForResponse((r) => r.request().headers()["rsc"] === "1");
    await p.evaluate(() => {
      (window as unknown as { next: { router: { refresh: () => void } } }).next.router.refresh();
    });
    await rsc;
    await jeda(500);
  };

  await p.goto(`${harap}#t=${token}`);
  const tombol = p.getByRole("button", { name: "Bukan saya, batalkan" });
  await expect(tombol).toBeVisible();
  await periksaBersih("sesudah hidrasi");
  await segarkanRouter();
  await periksaBersih("sesudah router.refresh");
  await expect(tombol).toBeVisible();

  const batal = p.waitForResponse((r) => r.request().method() === "POST" && new URL(r.url()).pathname === JALUR_PUBLIK_BATAL);
  await tombol.click();
  expect((await batal).status()).toBe(404);
  await expect(p.getByText("Tautan tidak berlaku", { exact: true })).toBeVisible();
  await periksaBersih("sesudah klik");
  await segarkanRouter();
  await periksaBersih("sesudah klik lalu router.refresh");
});

test("PA-5: Layanan Pelanggan melihat satu permintaan di antrean (email tak terdaftar tidak membuat permintaan), isian pemohon tampil sebagai teks, lalu mengambilnya; status Menunggu verifikasi (ADR-032 7.3 peran)", async ({ browser }) => {
  halamanLayanan = await konteksBaru(browser);
  await masuk(halamanLayanan, E2E.backoffice(), layanan.akun);
  // Spesifikasi lain di run ini tidak membuat permintaan pemulihan: antrean "Semua" berisi tepat satu baris.
  await tabAntrean(halamanLayanan, "Semua");
  await expect(halamanLayanan.getByRole("region", { name: "Antrean", exact: true }).locator("tbody tr")).toHaveCount(1);

  await tabAntrean(halamanLayanan, "Baru");
  const baris = barisPerusahaan(halamanLayanan, perusahaan.namaBadan);
  await expect(baris).toHaveCount(1);
  await expect(baris).toContainText("Formulir publik");
  await expect(baris).toContainText("Baru");
  const { detail } = await bukaDetail(halamanLayanan, perusahaan.namaBadan);
  const isian = detail.getByRole("group", { name: "Isian pemohon, belum diverifikasi" });
  await expect(isian).toContainText(isianTercatat[0]?.nama ?? "-");
  await expect(isian).toContainText(isianTercatat[0]?.keterangan ?? "-");

  await ambilPermintaan(halamanLayanan, perusahaan.namaBadan);
  await tabAntrean(halamanLayanan, "Menunggu verifikasi");
  await expect(barisPerusahaan(halamanLayanan, perusahaan.namaBadan)).toHaveCount(1);
});

test("PA-6: rekan melihat banner dan membuka halaman rekan; jawaban sesudah 5 menit dijawab 401 rc 2008 dengan sesi BFF tetap; login ulang menampilkan halaman password lalu kode WhatsApp walau sesi SSO aktif; sesudah kembali panel konfirmasi terbuka dari niat tanpa POST, terfokus, dan satu Enter dari papan ketik mencatat konfirmasi (KEPUTUSAN-910, ADR-032 7.3 J1)", async () => {
  test.setTimeout(900_000);
  const p = halamanRekan;
  await p.goto(`${E2E.korporat()}/kelola-hr`);
  const banner = p.locator(".rs-alert").filter({ hasText: "1 permintaan pemulihan rekan menunggu jawaban Anda" });
  await expect(banner).toBeVisible();
  await banner.getByRole("link", { name: "Lihat permintaan" }).click();
  await p.waitForURL(`${E2E.korporat()}${JALUR_REKAN}`);
  const menunggu = p.getByRole("region", { name: "Menunggu jawaban Anda" });
  await expect(menunggu.getByRole("listitem")).toHaveCount(1);

  // `auth_time` sesi rekan harus lebih tua dari jendela 5 menit supaya server meminta autentikasi ulang.
  const sisa = rekanMasukPada + JENDELA_LOGIN_ULANG_MS - Date.now();
  test.info().annotations.push({ type: "tunggu-jendela-login-ulang-ms", description: String(Math.max(0, sisa)) });
  if (sisa > 0) await jeda(sisa);
  await p.reload();
  await menunggu.getByRole("button", { name: "Konfirmasi", exact: true }).click();
  const pertama = tungguJawabanRekan(p);
  await panelKonfirmasi(p).getByRole("button", { name: "Ya, konfirmasi" }).click();
  const r = await pertama;
  expect(r.status()).toBe(401);
  expect(rc(await r.text())).toBe(RC.autentikasiUlang);
  const panelMasukUlang = p.getByRole("group", { name: "Masuk ulang" });
  await expect(panelMasukUlang).toBeVisible();
  expect(await statusSesi(p)).toBe(200);

  // Sejak tombol "Masuk ulang" ditekan sampai Enter ditekan, tidak ada POST jawaban rekan (tanpa POST otomatis, K-04).
  let postJawaban = 0;
  p.on("request", (q) => {
    if (q.method() === "POST" && /\/bff\/v1\/corporate\/access-recovery-requests\/[^/]+\/peer-responses$/.test(new URL(q.url()).pathname)) {
      postJawaban += 1;
    }
  });
  await panelMasukUlang.getByRole("button", { name: "Masuk ulang" }).click();
  await p.waitForURL((u) => u.origin === new URL(E2E.keycloak()).origin);
  // Sesi SSO Keycloak rekan masih aktif (masuk di persiapan, idle < 30 menit), tetapi max_age=0 tetap meminta password.
  await expect(p.locator("#kc-form-login #password")).toBeVisible();
  await masukUlang(p, rekan);
  await p.waitForURL((u) => u.origin === new URL(E2E.korporat()).origin && u.pathname === JALUR_REKAN);

  const panel = panelKonfirmasi(p);
  await expect(panel).toBeVisible();
  await expect(panel).toBeFocused();
  await jeda(1_000);
  expect(postJawaban).toBe(0);
  await p.keyboard.press("Tab");
  await expect(panel.getByRole("button", { name: "Batal" })).toBeFocused();
  await p.keyboard.press("Tab");
  await expect(panel.getByRole("button", { name: "Ya, konfirmasi" })).toBeFocused();
  const kedua = tungguJawabanRekan(p);
  await p.keyboard.press("Enter");
  expect((await kedua).ok()).toBe(true);
  expect(postJawaban).toBe(1);
  await expect(p.getByText("Jawaban Anda tercatat.", { exact: true })).toBeVisible();
  await expect(p.getByRole("region", { name: "Sudah Anda konfirmasi" }).getByRole("listitem")).toHaveCount(1);
});

test("PA-7: Layanan Pelanggan mencatat J1 dari konfirmasi rekan; status Terverifikasi (ADR-032 7.3 J1)", async () => {
  await catatJ1(halamanLayanan, perusahaan.namaBadan);
  await tabAntrean(halamanLayanan, "Terverifikasi");
  const baris = barisPerusahaan(halamanLayanan, perusahaan.namaBadan);
  await expect(baris).toHaveCount(1);
  await expect(baris).toContainText("Terverifikasi");
});

test("PA-8: Verifikator lain melihat verifikasi J1 bukan miliknya dan menyetujui; status Disetujui (masa tunggu) (US-1904 AC9)", async () => {
  const v = halamanVerifikator;
  await tabAntrean(v, "Terverifikasi");
  const { detail } = await bukaDetail(v, perusahaan.namaBadan);
  await expect(detail.getByText("Diverifikasi lewat J1 oleh Layanan Pelanggan (bukan Anda)")).toBeVisible();
  const setujui = detail.getByRole("button", { name: "Setujui", exact: true });
  await expect(setujui).toBeEnabled();
  await setujui.click();
  await expect(v.getByText("Disetujui.", { exact: true })).toBeVisible();
  await tabAntrean(v, "Disetujui");
  const baris = barisPerusahaan(v, perusahaan.namaBadan);
  await expect(baris).toHaveCount(1);
  await expect(baris).toContainText("Disetujui (masa tunggu)");
});

test("PA-9: pemohon yang masuk melihat banner pemilik berstatus Disetujui dan membatalkannya; antrean menandai permintaan Dibatalkan dengan Perlu diselidiki di tab Perlu diselidiki (ADR-032 7.3 Masa tunggu, R2.6, TD-251)", async ({ browser }) => {
  const p = await konteksBaru(browser);
  await masuk(p, E2E.korporat(), pemilik);
  await p.goto(`${E2E.korporat()}/verifikasi`);
  const banner = p.locator(".kp-pemulihan-milik");
  await expect(banner).toContainText("Ada permintaan pemulihan akses atas akun Anda");
  await expect(banner).toContainText("Disetujui (masa tunggu)");
  await banner.getByRole("button", { name: "Batalkan permintaan" }).click();
  await banner.getByRole("group", { name: "Batalkan permintaan pemulihan akses?" }).getByRole("button", { name: "Ya, batalkan" }).click();
  await expect(p.getByText("Permintaan dibatalkan.", { exact: true })).toBeVisible();
  await expect(p.locator(".kp-pemulihan-milik")).toHaveCount(0);

  const v = halamanVerifikator;
  await tabAntrean(v, "Disetujui");
  await expect(barisPerusahaan(v, perusahaan.namaBadan)).toHaveCount(0);
  await tabAntrean(v, "Perlu diselidiki");
  const baris = barisPerusahaan(v, perusahaan.namaBadan);
  await expect(baris).toHaveCount(1);
  await expect(baris).toContainText("Dibatalkan");
  await expect(baris).toContainText("Perlu diselidiki");
});

test("PA-10: akun dua sub-peran yang mencatat verifikasi melihat Setujui nonaktif beralasan pemisahan tugas; API menjawab 409 rc 3117 dan status tetap Terverifikasi (US-1904 AC9, KEPUTUSAN-940)", async ({ browser }) => {
  test.setTimeout(600_000);
  const publik = await konteksBaru(browser);
  const isian = isianPemohon(pemilik.email);
  isianTercatat.push(isian);
  expect((await ajukanPublik(publik, isian)).status()).toBe(202);

  const g = await konteksBaru(browser);
  await masuk(g, E2E.backoffice(), ganda.akun);
  await ambilPermintaan(g, perusahaan.namaBadan);
  await konfirmasiRekan(halamanRekan, rekan);
  await catatJ1(g, perusahaan.namaBadan);

  await tabAntrean(g, "Terverifikasi");
  const { detail, id } = await bukaDetail(g, perusahaan.namaBadan);
  await expect(detail.getByText("Diverifikasi lewat J1 oleh Layanan Pelanggan (oleh Anda)")).toBeVisible();
  const setujui = detail.getByRole("button", { name: "Setujui", exact: true });
  await expect(setujui).toBeDisabled();
  await expect(setujui).toHaveAccessibleDescription(PESAN_PEMISAHAN_TUGAS);

  const r = await bff(g, "POST", `/backoffice/v1/corporate-access-recovery-requests/${id}/approve`, {});
  expect(r.status).toBe(409);
  expect(rc(r.teks)).toBe(RC.pemulihanPemisahanTugas);
  await tabAntrean(g, "Terverifikasi");
  await expect(barisPerusahaan(g, perusahaan.namaBadan)).toHaveCount(1);
});

test("PA-11: isi audit tanpa password, kode WhatsApp, nomor WhatsApp, kunci TOTP, kode pemulihan akun skenario ini, dan tanpa nama serta keterangan isian pemohon (ADR-005)", async () => {
  test.setTimeout(180_000);
  let sisa = "?";
  for (let i = 0; i < 120 && sisa !== "0"; i++) {
    sisa = sql(E2E.dbRelay(), "SELECT count(*) FROM app.audit_outbox");
    if (sisa !== "0") await jeda(1_000);
  }
  expect(sisa).toBe("0");
  expect(E2E.kodeWa()).toMatch(/[A-Z]/);
  const rahasia: string[] = [E2E.kodeWa()];
  for (const a of [layanan.akun, verifikator.akun, ganda.akun, pemilik, rekan]) {
    rahasia.push(a.password, ...a.kodePemulihan);
    if (a.totpKunci !== null) rahasia.push(a.totpKunci);
    if (a.nomorWa !== null) rahasia.push(a.nomorWa, a.nomorWa.slice(1), `0${a.nomorWa.slice(3)}`, a.nomorWa.slice(3));
  }
  for (const i of isianTercatat) rahasia.push(i.nama, i.keterangan);
  expect(isianTercatat).toHaveLength(2);
  const isiAudit = sql(E2E.dbAudit(), "SELECT coalesce(string_agg(row_to_json(e)::text, E'\\n'), '') FROM audit.audit_event e");
  expect(isiAudit.length).toBeGreaterThan(0);
  // Bila gagal, hanya nomor urut yang dicetak, bukan nilainya.
  for (const [i, s] of rahasia.entries()) {
    expect(s.length, `nilai ke-${String(i)} terlalu pendek untuk dicari`).toBeGreaterThanOrEqual(6);
    expect(isiAudit.includes(s), `nilai ke-${String(i)} muncul di audit`).toBe(false);
  }
});
