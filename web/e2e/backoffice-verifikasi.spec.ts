// US-201 (Verifikasi identitas KTP/KK) bagian Back Office, BR-004/BR-008, AB-03/AB-05: uji ujung ke ujung di peramban
// sungguhan (F1-T70 versi backoffice, KEPUTUSAN-1494). Pasien diperankan test lewat API pasien (aplikasi mobile ada di
// repositori terpisah, CR-019; lib/pasien.ts): daftar, aktivasi, login PKCE, konfirmasi data diri, unggah foto KTP ke
// object storage, ajukan NIK. Verifikator memakai layar Back Office dengan backend, OpenBao, object storage, relay audit,
// dan database audit sungguhan. NIK staf Verifikator diisi Super Admin lewat API Kelola admin (US-208, KEPUTUSAN-294).
//
//   VI-1  AC1: antrean urut dari yang terlama, NIK termasking di antrean; detail memuat data diri, NIK lengkap, dan foto
//         dokumen (membuka foto tercatat E-05).
//   VI-2  AC3, AC3a: penolakan tanpa alasan dan "Lainnya" tanpa keterangan tidak tersimpan; penolakan dengan alasan
//         menjadi "Ditolak", alasan dan keterangan tampil ke pasien, pasien dapat mengunggah ulang.
//   VI-3  AC2 (status), AC5: dua Verifikator membuka pengajuan yang sama; keputusan pertama tersimpan ("Disetujui"),
//         yang kedua diberi tahu "Pengajuan sudah diputuskan". Pemberitahuan ke pasien (US-1001) di VI-7.
//   VI-4  AC8: Verifikator yang NIK stafnya sama dengan NIK pengajuan tidak melihat tombol setuju/tolak; API menolak
//         dengan pesan pemisahan tugas (`RC.pemisahanTugas`) dan percobaan tercatat E-07 hasil gagal; status tidak berubah.
//   VI-5  AC6: akun bukan Verifikator tidak dapat membuka antrean, detail, atau foto dokumen (403) dan penolakan tercatat
//         di security log `access_denied`; menu Verifikasi identitas tidak tampil.
//   VI-6  TD-831 (KEPUTUSAN-1912): admin yang juga Petugas PDP memperbaiki nama subjek berstatus Disetujui (US-1603 AC5)
//         sehingga verifikasi ulang terbuka atas namanya; di layar Verifikator ia melihat penjelasan bahwa pengajuan itu
//         harus diputuskan Verifikator lain, tanpa tombol setuju/tolak; Verifikator lain melihat tombolnya.
//   VI-7  AC2, AC3 (pemberitahuan, US-1001): pasien yang pengajuannya ditolak (VI-2) lalu disetujui (VI-3) menerima
//         notifikasi di dalam aplikasi untuk masing-masing keputusan, menunjuk pengajuannya.
//   VI-8  AC7: NIK pengajuan pasien lain disetujui sebagai pemilik akun (pasien 2) sesudah pasien 4 mengajukan NIK yang
//         sama; Setujui dijawab "NIK sudah dipakai", tombol Setujui nonaktif, alasan "NIK tidak tersedia" terpilih;
//         penolakan tersimpan dan pasien melihat alasan `nik_unavailable` serta notifikasi penolakan.
//   VI-9  AC4: pengajuan anak dengan KK (anggota keluarga, US-108) menampilkan hubungan dan pemilik akun (nama, tanggal
//         lahir, status identitas) untuk dicocokkan dengan KK; pemilik akun tidak tercantum → tolak dengan alasan itu,
//         pasien melihat alasan dan dapat mengunggah ulang; pengajuan ulang disetujui (TC-US-201-10, -11).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-verifikasi.spec.ts` (stack sekali pakai;
// KEPUTUSAN-816, KEPUTUSAN-820), bukan oleh vitest atau scripts/verify.sh. Mode serial. Data sintetis; NIK sintetis hanya
// di memori proses test. Cuplikan layar opsional: E2E_CUPLIKAN=<direktori lokal> (antrean dengan NIK termasking; panel VI-6 memuat NIK sintetis).

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { masuk, pngSintetis } from "./lib/alur.ts";
import { sqlAudit, tungguRelayAudit } from "./lib/audit.ts";
import { bff, rc } from "./lib/bff.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { buatAdmin } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import {
  ajukanIdentitas,
  apiPasien,
  nikSintetis,
  pasienAktif,
  penerimaPemilik,
  statusIdentitas,
  tambahAnggotaKeluarga,
  type PasienAktif,
} from "./lib/pasien.ts";

test.describe.configure({ mode: "serial" });

const konteks: BrowserContext[] = [];
const NAMA_1 = "Ayu Pertama Sintetis";
const NAMA_2 = "Bima Kedua Sintetis";
const NIK_1 = nikSintetis();
const NIK_2 = nikSintetis();
const KETERANGAN = "Foto terpotong di bagian bawah, mohon unggah ulang.";

let p1: PasienAktif;
let p2: PasienAktif;
let cr1 = "";
let cr2 = "";
let req1 = "";
let req2 = "";
let v1: Page;
let v2: Page;
let v3: Page;
let pCs: Page;
let v2Id = "";
let csId = "";
let pSuper: Page;
let browserUji: Browser;

/** Konteks peramban baru per aktor. `bypassCSP` hanya untuk membuka foto dokumen (object storage uji http, TD-190). */
async function halamanBaru(browser: Browser, bukaDokumen = false): Promise<Page> {
  const k = await browser.newContext({
    bypassCSP: bukaDokumen,
    locale: "id-ID",
    timezoneId: "Asia/Jakarta",
    viewport: { width: 1440, height: 900 },
  });
  konteks.push(k);
  return k.newPage();
}

/** Admin berperan Verifikator dengan NIK staf, diberikan Super Admin lewat API Kelola admin (bukan SQL: blind index). */
async function verifikator(
  pSuper: Page,
  awalan: string,
  nikStaf: string,
  browser: Browser,
  bukaDokumen = false,
  subPeran: readonly string[] = ["verifier"],
): Promise<{ page: Page; id: string }> {
  const a = await buatAdmin(awalan, ["content"]);
  const r = await bff(pSuper, "PUT", `/backoffice/v1/admin-accounts/${a.accountId}/sub-roles`, { sub_roles: subPeran, staff_nik: nikStaf });
  expect(r.status, r.teks).toBe(200);
  const page = await halamanBaru(browser, bukaDokumen);
  await masuk(page, E2E.backoffice(), a.akun);
  return { page, id: a.accountId };
}

/** Membuka antrean dari menu dan menunggu daftar tampil. */
async function bukaAntrean(p: Page): Promise<void> {
  // CR-063: `/` adalah halaman "Pilih aplikasi"; menu Verifikasi identitas milik aplikasi Aplikasi Pasien.
  await p.goto(`${E2E.backoffice()}/aplikasi/pasien`);
  await p.getByRole("navigation", { name: "Menu" }).getByRole("link", { name: /^Verifikasi identitas/ }).click();
  await expect(p.getByRole("heading", { level: 1, name: "Antrean verifikasi identitas" })).toBeVisible();
  await expect(p.getByLabel("Memuat antrean")).toHaveCount(0);
}

async function periksa(p: Page, nama: string): Promise<void> {
  await p.getByRole("button", { name: `Periksa pengajuan ${nama}` }).click();
  await expect(p.getByTestId("nik-lengkap")).toBeVisible();
}

function baris(p: Page) {
  return p.getByRole("table", { name: "Antrean verifikasi identitas" }).locator("tbody tr");
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(900_000);
  // Satu konteks peramban per pasien: sesi Keycloak realm `pasien` pasien pertama tidak boleh terbawa ke aktivasi kedua.
  p1 = await pasienAktif(await halamanBaru(browser), "pasien-verif-1", NAMA_1);
  p2 = await pasienAktif(await halamanBaru(browser), "pasien-verif-2", NAMA_2);
  cr1 = await penerimaPemilik(p1.token.access, NAMA_1);
  cr2 = await penerimaPemilik(p2.token.access, NAMA_2);
  req1 = await ajukanIdentitas(p1.token.access, cr1, NIK_1, pngSintetis(11));
  req2 = await ajukanIdentitas(p2.token.access, cr2, NIK_2, pngSintetis(22));

  browserUji = browser;
  const su = await buatAdmin("super-verif", ["super_admin"]);
  pSuper = await halamanBaru(browser);
  await masuk(pSuper, E2E.backoffice(), su.akun);
  v1 = (await verifikator(pSuper, "verifikator-1", nikSintetis(), browser, true)).page;
  // NIK staf V2 = NIK pengajuan pasien 2: V2 diperlakukan sebagai pemilik akun itu (AC8, KEPUTUSAN-294 opsi A).
  const b = await verifikator(pSuper, "verifikator-2", NIK_2, browser);
  v2 = b.page;
  v2Id = b.id;
  v3 = (await verifikator(pSuper, "verifikator-3", nikSintetis(), browser)).page;
  const cs = await buatAdmin("cs-verif", ["customer_service"]);
  csId = cs.accountId;
  pCs = await halamanBaru(browser);
  await masuk(pCs, E2E.backoffice(), cs.akun);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("VI-1: antrean terlama dulu dengan NIK termasking; detail memuat data diri, NIK lengkap, dan foto (AC1)", async () => {
  await bukaAntrean(v1);
  const nama = await baris(v1).locator("th").allInnerTexts();
  expect(nama.indexOf(NAMA_1)).toBeGreaterThanOrEqual(0);
  expect(nama.indexOf(NAMA_2)).toBeGreaterThan(nama.indexOf(NAMA_1));
  const b1 = baris(v1).filter({ hasText: NAMA_1 });
  await expect(b1).toContainText("Pemilik akun");
  await expect(b1).toContainText("KTP");
  await expect(b1).toContainText(NIK_1.slice(-4));
  // Antrean tidak pernah menampilkan NIK lengkap.
  expect((await v1.locator("main").innerText()).includes(NIK_1)).toBe(false);
  await cuplik(v1, "verifikasi-antrean");

  await periksa(v1, NAMA_1);
  await expect(v1.getByTestId("nik-lengkap")).toContainText(NIK_1);
  const data = v1.getByRole("region", { name: "Detail pengajuan" });
  await expect(data).toContainText("Pemilik akun");
  await expect(data).toContainText("Perempuan");
  await expect(data).toContainText("17 Mei 1990");
  const foto = v1.getByRole("region", { name: "Foto dokumen" });
  const url = v1.waitForResponse((r) => new URL(r.url()).pathname.endsWith(`/${req1}/document-photo-url`));
  await foto.getByRole("button", { name: "Tampilkan foto dokumen" }).click();
  // URL unduh bertanda tangan berumur pendek memberikan gambar dokumen (berkas diproses ulang backend saat disimpan,
  // jadi bukan byte unggahan apa adanya).
  const r = await url;
  expect(r.status()).toBe(200);
  const tautan = ((await r.json()) as { data: { url: string } }).data.url;
  const unduh = await fetch(tautan);
  expect(unduh.status).toBe(200);
  expect(unduh.headers.get("content-type") ?? "").toMatch(/^image\/(png|jpeg)$/);
  expect((await unduh.arrayBuffer()).byteLength).toBeGreaterThan(0);
  const img = foto.locator("img");
  await expect(img).toBeVisible();
  await expect.poll(() => img.evaluate((e) => (e as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);

  // E-05: Verifikator membuka foto dokumen (aktor V1, objek dokumen identitas, subjek penerima layanan).
  await tungguRelayAudit();
  expect(
    Number(
      sqlAudit(
        `SELECT count(*) FROM audit.audit_event e
          WHERE e.event_code = 'e_05' AND e.outcome = 'success' AND e.subject_id = :'cr'`,
        { cr: cr1 },
      ),
    ),
  ).toBeGreaterThanOrEqual(1);
});

test("VI-2: penolakan wajib beralasan; Lainnya wajib keterangan; alasan tampil ke pasien yang dapat mengunggah ulang (AC3, AC3a)", async () => {
  const alasan = v1.getByLabel("Alasan penolakan");
  const ket = v1.getByLabel(/^Keterangan tambahan/);
  await v1.getByRole("button", { name: "Tolak", exact: true }).click();
  await expect(v1.getByText("Pilih alasan untuk menolak.")).toBeVisible();
  await alasan.selectOption("other");
  await v1.getByRole("button", { name: "Tolak", exact: true }).click();
  await expect(v1.getByText("Keterangan wajib diisi untuk alasan Lainnya.")).toBeVisible();
  expect((await statusIdentitas(p1.token.access, cr1)).status).toBe("pending");
  // NEGATIF di API: "Lainnya" tanpa keterangan ditolak 422 walau layar dilewati.
  expect((await bff(v1, "POST", `/backoffice/v1/identity-verifications/${req1}/reject`, { reason_code: "other" })).status).toBe(422);
  expect((await statusIdentitas(p1.token.access, cr1)).status).toBe("pending");

  await alasan.selectOption("photo_unreadable");
  await ket.fill(KETERANGAN);
  await v1.getByRole("button", { name: "Tolak", exact: true }).click();
  await expect(v1.getByText("Pengajuan ditolak. Alasan tampil ke pasien dan pasien dapat mengunggah ulang.")).toBeVisible();
  await expect(baris(v1).filter({ hasText: NAMA_1 })).toHaveCount(0);

  const s = await statusIdentitas(p1.token.access, cr1);
  expect(s).toEqual(expect.objectContaining({ status: "rejected", rejection_reason: "photo_unreadable", rejection_note: KETERANGAN, can_submit: true }));
  // Pasien mengunggah ulang: pengajuan baru masuk antrean lagi.
  req1 = await ajukanIdentitas(p1.token.access, cr1, NIK_1, pngSintetis(33));
  expect((await statusIdentitas(p1.token.access, cr1)).status).toBe("pending");
});

test("VI-3: dua Verifikator membuka pengajuan yang sama; hanya keputusan pertama tersimpan (AC2 status, AC5)", async () => {
  await bukaAntrean(v1);
  await periksa(v1, NAMA_1);
  await bukaAntrean(v3);
  await periksa(v3, NAMA_1);

  await v1.getByRole("button", { name: "Setujui" }).click();
  await expect(v1.getByText("Pengajuan disetujui. Status baru tampil di aplikasi pasien.")).toBeVisible();
  expect((await statusIdentitas(p1.token.access, cr1)).status).toBe("approved");

  await v3.getByRole("button", { name: "Setujui" }).click();
  await expect(v3.getByText("Pengajuan sudah diputuskan", { exact: true })).toBeVisible();
  await expect(v3.getByText("Pengajuan sudah diputuskan. Keputusan pertama yang tersimpan yang berlaku.")).toBeVisible();
  // NEGATIF di API: penolakan sesudah keputusan pertama dijawab 409 3204 dan status tetap Disetujui.
  const r = await bff(v3, "POST", `/backoffice/v1/identity-verifications/${req1}/reject`, { reason_code: "photo_unreadable" });
  expect([r.status, rc(r.teks)]).toEqual([409, RC.sudahDiputuskan]);
  expect((await statusIdentitas(p1.token.access, cr1)).status).toBe("approved");
});

test("VI-4: Verifikator tidak dapat memutuskan pengajuan yang terkait dirinya; percobaan tercatat E-07 (AC8)", async () => {
  await bukaAntrean(v2);
  await periksa(v2, NAMA_2);
  const detail = v2.getByRole("region", { name: "Detail pengajuan" });
  await expect(detail.getByText(/Anda tidak dapat memutuskan pengajuan ini\./)).toBeVisible();
  await expect(v2.getByRole("button", { name: "Setujui" })).toHaveCount(0);
  await expect(v2.getByRole("button", { name: "Tolak", exact: true })).toHaveCount(0);

  for (const [jalur, badan] of [
    [`/backoffice/v1/identity-verifications/${req2}/approve`, undefined],
    [`/backoffice/v1/identity-verifications/${req2}/reject`, { reason_code: "photo_unreadable" }],
  ] as const) {
    const r = await bff(v2, "POST", jalur, badan);
    expect([r.status, rc(r.teks)], jalur).toEqual([409, RC.pemisahanTugas]);
    expect(r.teks).toContain("pemisahan tugas");
  }
  expect((await statusIdentitas(p2.token.access, cr2)).status).toBe("pending");

  await tungguRelayAudit();
  expect(
    Number(
      sqlAudit(
        `SELECT count(*) FROM audit.audit_event e
          WHERE e.event_code = 'e_07' AND e.outcome = 'failure' AND e.actor_account_id = :'v2' AND e.subject_id = :'cr'`,
        { v2: v2Id, cr: cr2 },
      ),
    ),
  ).toBeGreaterThanOrEqual(2);
  // Verifikator lain dapat memutuskannya.
  await bukaAntrean(v1);
  await periksa(v1, NAMA_2);
  await expect(v1.getByRole("button", { name: "Setujui" })).toBeVisible();
});

test("VI-5: bukan Verifikator ditolak membuka antrean, detail, dan foto dokumen; penolakan tercatat (AC6)", async () => {
  await pCs.goto(`${E2E.backoffice()}/aplikasi/pasien`);
  await expect(pCs.getByRole("navigation", { name: "Menu" }).getByRole("link", { name: /^Verifikasi identitas/ })).toHaveCount(0);
  for (const [metode, jalur] of [
    ["GET", "/backoffice/v1/identity-verifications"],
    ["GET", `/backoffice/v1/identity-verifications/${req2}`],
    ["POST", `/backoffice/v1/identity-verifications/${req2}/document-photo-url`],
    ["POST", `/backoffice/v1/identity-verifications/${req2}/approve`],
  ] as const) {
    expect((await bff(pCs, metode, jalur)).status, `${metode} ${jalur}`).toBe(403);
  }
  await pCs.goto(`${E2E.backoffice()}/verifikasi`);
  await expect(pCs.getByText(NAMA_2)).toHaveCount(0);
  await expect(pCs.getByText(NIK_2.slice(-4))).toHaveCount(0);

  // Security log (KU-03): penolakan peran dicatat dengan akun dan pola rute, tanpa NIK.
  const log = readFileSync(join(E2E.direktoriKerja(), "log", "api.log"), "utf8");
  const tolak = log.split("\n").filter((l) => l.includes("access_denied") && l.includes(csId));
  expect(tolak.some((l) => l.includes("document-photo-url"))).toBe(true);
  expect(log.includes(NIK_2)).toBe(false);
});

test("VI-6: verifikasi ulang dari perbaikan data oleh admin itu sendiri dijelaskan, tanpa tombol keputusan (TD-831)", async () => {
  test.setTimeout(600_000);
  const nama = "Citra Ketiga Sintetis";
  const namaBaru = "Citra Ketiga Sintetika";
  const p3 = await pasienAktif(await halamanBaru(browserUji), "pasien-verif-3", nama);
  const cr3 = await penerimaPemilik(p3.token.access, nama);
  const req3 = await ajukanIdentitas(p3.token.access, cr3, nikSintetis(), pngSintetis(33));
  const setuju = await bff(v1, "POST", `/backoffice/v1/identity-verifications/${req3}/approve`);
  expect(setuju.status, setuju.teks).toBe(200);
  expect((await statusIdentitas(p3.token.access, cr3)).status).toBe("approved");

  // Pasien meminta perbaikan; admin Verifikator + Petugas PDP memprosesnya dan memperbaiki nama (US-1603 AC5).
  const minta = await apiPasien("POST", "/patient/v1/data-subject-requests", p3.token.access, {
    request_type: "rectification",
    care_recipient_id: cr3,
    detail: "Nama saya salah eja, mohon diperbaiki (data sintetis).",
  });
  expect(minta.status, minta.teks).toBe(201);
  const dsr = (JSON.parse(minta.teks) as { data: { request_id: string } }).data.request_id;
  const ganda = await verifikator(pSuper, "verif-pdp", nikSintetis(), browserUji, false, ["verifier", "privacy_officer"]);
  const mulai = await bff(ganda.page, "POST", `/backoffice/v1/data-subject-requests/${dsr}/start`);
  expect(mulai.status, mulai.teks).toBe(200);
  const jalur = `/backoffice/v1/data-subject-requests/${dsr}/subject-profile`;
  const profil = await bff(ganda.page, "GET", jalur);
  expect(profil.status, profil.teks).toBe(200);
  const d = (JSON.parse(profil.teks) as { data: { birth_date: string; sex: string } }).data;
  const ubah = await bff(ganda.page, "PUT", jalur, { full_name: namaBaru, birth_date: d.birth_date, sex: d.sex });
  expect(ubah.status, ubah.teks).toBe(200);
  expect((JSON.parse(ubah.teks) as { data: { reverification_requested: boolean } }).data.reverification_requested).toBe(true);

  // Pembuat verifikasi ulang: penjelasan, tanpa tombol keputusan.
  await bukaAntrean(ganda.page);
  await periksa(ganda.page, namaBaru);
  await expect(ganda.page.getByText("Pengajuan ini terbuka karena perbaikan data oleh Anda")).toBeVisible();
  await expect(ganda.page.getByText(/harus diputuskan Verifikator lain/)).toBeVisible();
  await expect(ganda.page.getByRole("button", { name: "Setujui" })).toHaveCount(0);
  await expect(ganda.page.getByRole("button", { name: "Tolak" })).toHaveCount(0);
  await cuplik(ganda.page, "verifikasi-buatan-sendiri");

  // NEGATIF: Verifikator lain tidak melihat penjelasan itu dan dapat memutuskan.
  await bukaAntrean(v3);
  await periksa(v3, namaBaru);
  await expect(v3.getByRole("button", { name: "Setujui" })).toBeVisible();
  await expect(v3.getByText("Pengajuan ini terbuka karena perbaikan data oleh Anda")).toHaveCount(0);
});

/** Notifikasi di dalam aplikasi milik pasien (US-1001) yang menunjuk pengajuan verifikasi `idPengajuan`. */
async function notifikasiPengajuan(akses: string, idPengajuan: string): Promise<string[]> {
  const r = await apiPasien("GET", "/patient/v1/notifications?limit=100", akses);
  expect(r.status, r.teks).toBe(200);
  const items = (JSON.parse(r.teks) as { data: { items: { event_type: string; target_type: string | null; target_id: string | null }[] } }).data.items;
  return items
    .filter((n) => n.target_type === "identity_verification_request" && n.target_id === idPengajuan)
    .map((n) => n.event_type);
}

test("VI-7: pasien diberi tahu di dalam aplikasi untuk penolakan dan persetujuan pengajuannya (AC2, AC3)", async () => {
  const r = await apiPasien("GET", "/patient/v1/notifications?limit=100", p1.token.access);
  expect(r.status, r.teks).toBe(200);
  const items = (JSON.parse(r.teks) as { data: { items: { event_type: string; target_type: string | null }[] } }).data.items;
  const identitas = items.filter((n) => n.target_type === "identity_verification_request").map((n) => n.event_type);
  // VI-2 menolak pengajuan pertama, VI-3 menyetujui pengajuan ulang: tepat satu pemberitahuan per keputusan.
  expect(identitas.filter((e) => e === "identity_rejected")).toHaveLength(1);
  expect(identitas.filter((e) => e === "identity_approved")).toHaveLength(1);
  expect(await notifikasiPengajuan(p1.token.access, req1)).toEqual(["identity_approved"]);
});

test("VI-8: NIK yang sudah disetujui sebagai pemilik akun lain tidak dapat disetujui; ditolak dengan NIK tidak tersedia (AC7)", async () => {
  test.setTimeout(600_000);
  const nama = "Dimas Keempat Sintetis";
  const p4 = await pasienAktif(await halamanBaru(browserUji), "pasien-verif-4", nama);
  const cr4 = await penerimaPemilik(p4.token.access, nama);
  // NIK yang sudah disetujui ditolak saat diajukan (US-106 AC4, `3202`), jadi bentrok AC7 terjadi bila NIK disetujui
  // untuk akun lain sesudah pengajuan: pasien 4 mengajukan NIK_2 selagi pengajuan pasien 2 (VI-4) masih menunggu,
  // lalu pengajuan pasien 2 disetujui.
  const req4 = await ajukanIdentitas(p4.token.access, cr4, NIK_2, pngSintetis(44));
  const setuju = await bff(v1, "POST", `/backoffice/v1/identity-verifications/${req2}/approve`);
  expect(setuju.status, setuju.teks).toBe(200);

  await bukaAntrean(v1);
  await periksa(v1, nama);
  await v1.getByRole("button", { name: "Setujui" }).click();
  await expect(v1.getByText("NIK sudah dipakai", { exact: true })).toBeVisible();
  await expect(v1.getByRole("button", { name: "Setujui" })).toBeDisabled();
  await expect(v1.getByLabel("Alasan penolakan")).toHaveValue("nik_unavailable");
  await cuplik(v1, "verifikasi-nik-terpakai");
  expect((await statusIdentitas(p4.token.access, cr4)).status).toBe("pending");
  // NEGATIF di API: persetujuan langsung tetap 409 NIK terpakai.
  const r = await bff(v1, "POST", `/backoffice/v1/identity-verifications/${req4}/approve`);
  expect([r.status, rc(r.teks)]).toEqual([409, RC.nikTerpakai]);

  await v1.getByRole("button", { name: "Tolak", exact: true }).click();
  await expect(v1.getByText("Pengajuan ditolak. Alasan tampil ke pasien dan pasien dapat mengunggah ulang.")).toBeVisible();
  const s = await statusIdentitas(p4.token.access, cr4);
  expect(s).toEqual(expect.objectContaining({ status: "rejected", rejection_reason: "nik_unavailable" }));
  expect(await notifikasiPengajuan(p4.token.access, req4)).toEqual(["identity_rejected"]);
  // Pemilik NIK yang disetujui lebih dulu tidak terpengaruh.
  expect((await statusIdentitas(p2.token.access, cr2)).status).toBe("approved");
});

test("VI-9: pengajuan anak dengan KK memuat pemilik akun untuk dicocokkan; tidak tercantum ditolak, pengajuan ulang disetujui (AC4)", async () => {
  test.setTimeout(600_000);
  const namaAnak = "Elok Anak Sintetis";
  // Pemilik akun pasien 1 (NAMA_1, lahir 17 Mei 1990, identitas Disetujui di VI-3) menambah anak.
  const crAnak = await tambahAnggotaKeluarga(p1.token.access, {
    nama: namaAnak,
    hubungan: "child",
    tanggalLahir: "2019-03-14",
    nik: nikSintetis(),
    foto: pngSintetis(55),
  });
  expect((await statusIdentitas(p1.token.access, crAnak)).status).toBe("pending");

  await bukaAntrean(v1);
  const b = baris(v1).filter({ hasText: namaAnak });
  await expect(b).toContainText("Anggota keluarga");
  await expect(b).toContainText("KK");
  await periksa(v1, namaAnak);
  const data = v1.getByRole("region", { name: "Detail pengajuan" });
  await expect(data).toContainText("Anggota keluarga");
  await expect(data).toContainText("Anak");
  await expect(data).toContainText("14 Mar 2019");
  const pemilik = data.getByRole("region", { name: "Pemilik akun" });
  await expect(pemilik).toContainText(NAMA_1);
  await expect(pemilik).toContainText("17 Mei 1990");
  await expect(pemilik).toContainText("Disetujui");
  await expect(data.getByText(/Cocokkan nama dan tanggal lahir pemilik akun di atas/)).toBeVisible();
  // NIK pemilik akun tidak pernah tampil di pengajuan anak.
  expect((await v1.locator("main").innerText()).includes(NIK_1)).toBe(false);
  await cuplik(v1, "verifikasi-kk-anak");

  await v1.getByLabel("Alasan penolakan").selectOption("guardian_not_listed");
  await v1.getByRole("button", { name: "Tolak", exact: true }).click();
  await expect(v1.getByText("Pengajuan ditolak. Alasan tampil ke pasien dan pasien dapat mengunggah ulang.")).toBeVisible();
  const s = await statusIdentitas(p1.token.access, crAnak);
  expect(s).toEqual(expect.objectContaining({ status: "rejected", rejection_reason: "guardian_not_listed", can_submit: true }));

  // Pasien mengunggah ulang KK yang benar; Verifikator menyetujuinya (TC-US-201-11).
  const ulang = await ajukanIdentitas(p1.token.access, crAnak, nikSintetis(), pngSintetis(66));
  await bukaAntrean(v1);
  await periksa(v1, namaAnak);
  await expect(v1.getByRole("region", { name: "Pemilik akun" })).toContainText(NAMA_1);
  await v1.getByRole("button", { name: "Setujui" }).click();
  await expect(v1.getByText("Pengajuan disetujui. Status baru tampil di aplikasi pasien.")).toBeVisible();
  expect((await statusIdentitas(p1.token.access, crAnak)).status).toBe("approved");
  expect(await notifikasiPengajuan(p1.token.access, ulang)).toEqual(["identity_approved"]);
});
