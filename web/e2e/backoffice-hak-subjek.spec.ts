// US-1603 (Proses permintaan hak subjek data), BR-106/BR-111: uji ujung ke ujung di peramban sungguhan. Pasien
// diperankan test lewat API pasien (aplikasi mobile ada di repositori terpisah, CR-019; lib/pasien.ts); Petugas PDP
// memakai layar Back Office dengan backend, enkripsi keterangan dan tanggapan (OpenBao Transit), relay audit, dan
// database audit sungguhan.
//
//   HS-1  AC1, AC3, AC7: permintaan baru tampil di antrean dengan sisa waktu; Petugas PDP membuka permintaan
//         (keterangan pemohon terlihat), mulai memproses, menyelesaikan dengan tanggapan (dikonfirmasi lebih dulu);
//         pasien melihat status Selesai dan isi tanggapan lewat API pasien.
//   HS-2  AC2: permintaan dengan sisa waktu 12 jam atau kurang ditandai Mendesak di antrean dan halaman permintaan.
//         Waktu pengajuan digeser di database sekali pakai (superuser, trigger penolak dilewati) karena jam server tidak
//         dapat dimundurkan di E2E; batas tepat 12 jam diuji di test Rust (`privacy_dsr_backoffice.rs`).
//   HS-3  AC3 + US-1605 AC3: penghapusan tidak dapat dinyatakan Selesai; Petugas PDP menolak dengan alasan kewajiban
//         simpan; pasien melihat penolakan, kode alasan, dan tanggapannya.
//   HS-5  AC6: permintaan pembatasan yang Selesai membuat akun pasien "Pemrosesan dibatasi" (pasien melihatnya lewat
//         API pasien); Petugas PDP mencabutnya atas permintaan pasien setelah konfirmasi, akun kembali Normal; E-13
//         penerapan dan pencabutan tercatat; mencabut ulang ditolak API (409). Dijalankan tepat sesudah HS-1 karena
//         pengajuan wajib autentikasi ulang pasien dalam 5 menit.
//   HS-4  Hanya sub-peran Petugas PDP: Super Admin tidak melihat menu, layar menolak, API 403. Membuka permintaan oleh
//         Petugas PDP tercatat E-05; keterangan dan tanggapan tidak pernah masuk audit trail dan tersimpan terenkripsi.
//   HS-6  AC7: permintaan informasi dikerjakan di luar sistem; Petugas PDP menyelesaikannya dengan tanggapan dan berkas
//         bukti (unggah langsung ke object storage lewat slot), lalu membuka bukti lewat URL berumur pendek (E-05 atas
//         berkas tercatat). Berkas yang bukan PDF/JPG/PNG ditolak di layar sebelum dikirim; slot milik orang lain ditolak
//         API (422) tanpa efek; Super Admin 403; pasien tidak melihat bukti. Memakai pasien baru (autentikasi ulang
//         pengajuan dalam 5 menit).
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh backoffice-hak-subjek.spec.ts` (stack sekali pakai;
// KEPUTUSAN-816, KEPUTUSAN-820), bukan oleh vitest atau scripts/verify.sh. Mode serial. Data sintetis. Cuplikan layar
// opsional: E2E_CUPLIKAN=<direktori lokal>.

import { randomUUID } from "node:crypto";
import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { masuk, pngSintetis } from "./lib/alur.ts";
import { sqlAudit, tungguRelayAudit } from "./lib/audit.ts";
import { bff } from "./lib/bff.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { buatAdmin, sql } from "./lib/fixture.ts";
import { E2E } from "./lib/lingkungan.ts";
import { apiPasien, pasienAktif, type PasienAktif } from "./lib/pasien.ts";

test.describe.configure({ mode: "serial" });

const konteks: BrowserContext[] = [];
/** Penanda sintetis unik per run; dipakai untuk memastikan keterangan dan tanggapan tidak pernah masuk audit trail. */
const PENANDA = `Uji${randomUUID().slice(0, 8)}`;
const KETERANGAN = `Mohon perbaiki alamat domisili saya menjadi Jalan Melati Sintetis 7, Bandung (${PENANDA} keterangan).`;
const TANGGAPAN = `Alamat domisili Anda sudah kami perbaiki sesuai permintaan. Silakan periksa di menu Profil (${PENANDA} tanggapan).`;
const ALASAN = `Data transaksi dan rekam medis wajib disimpan sesuai ketentuan retensi, sehingga belum dapat dihapus (${PENANDA} tolak).`;

interface Permintaan {
  readonly id: string;
  readonly nomor: string;
}

let pasien: PasienAktif;
let penerima = "";
let pPdp: Page;
let pSuper: Page;
let pdpId = "";
let pdpAkun: Awaited<ReturnType<typeof buatAdmin>>["akun"];
let r1: Permintaan;

async function halamanBaru(browser: Browser, unggah = false): Promise<Page> {
  // bypassCSP hanya untuk unggah langsung ke object storage uji http (TD-190); konteks lain memakai CSP sungguhan.
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta", viewport: { width: 1440, height: 900 } });
  konteks.push(k);
  return k.newPage();
}

async function ajukan(jenis: string, keterangan?: string): Promise<Permintaan> {
  const r = await apiPasien("POST", "/patient/v1/data-subject-requests", pasien.token.access, {
    request_type: jenis,
    care_recipient_id: penerima,
    ...(keterangan === undefined ? {} : { detail: keterangan }),
  });
  expect(r.status, r.teks).toBe(201);
  const d = (JSON.parse(r.teks) as { data: { request_id: string; request_number: string; status: string } }).data;
  expect(d.status).toBe("received");
  return { id: d.request_id, nomor: d.request_number };
}

interface LihatPasien {
  status: string;
  stages: { status: string; reason_code: string | null }[];
  response: { text: string | null; responded_at: string } | null;
}

async function lihatPasien(id: string): Promise<LihatPasien> {
  const r = await apiPasien("GET", `/patient/v1/data-subject-requests/${id}`, pasien.token.access);
  expect(r.status, r.teks).toBe(200);
  return (JSON.parse(r.teks) as { data: LihatPasien }).data;
}

function barisAntrean(p: Page) {
  return p.getByRole("table", { name: "Antrean permintaan hak subjek data" }).locator("tbody tr");
}

async function bukaAntrean(p: Page): Promise<void> {
  // CR-063: menu Hak subjek data ada di aplikasi "Aplikasi Pasien".
  await p.goto(`${E2E.backoffice()}/aplikasi/pasien`);
  await p
    .getByRole("navigation", { name: "Menu" })
    .getByRole("link", { name: /^Hak subjek/ })
    .click();
  await expect(p.getByRole("heading", { level: 1, name: "Permintaan hak subjek data" })).toBeVisible();
  await expect(p.getByLabel("Memuat antrean")).toHaveCount(0);
}

test.beforeAll(async ({ browser }) => {
  test.setTimeout(600_000);
  const [pdp, superAdmin] = [await buatAdmin("pdp-hak-subjek", ["privacy_officer"]), await buatAdmin("super-hak-subjek", ["super_admin"])];
  pdpId = pdp.accountId;
  pdpAkun = pdp.akun;
  pPdp = await halamanBaru(browser);
  await masuk(pPdp, E2E.backoffice(), pdp.akun);
  pSuper = await halamanBaru(browser);
  await masuk(pSuper, E2E.backoffice(), superAdmin.akun);
  // Pasien terakhir: token-nya dipakai mengajukan permintaan yang wajib autentikasi ulang dalam 5 menit (US-1602 AC1).
  const pPasien = await halamanBaru(browser);
  pasien = await pasienAktif(pPasien, "pasien-hak-subjek", "Sari Pasien Sintetis");
  penerima = sql(
    E2E.dbSuperuser(),
    `SELECT cr.id::text FROM app.care_recipient cr JOIN app.patient p ON p.id = cr.patient_id
      WHERE p.account_id = :'akun' AND cr.is_account_owner AND cr.deleted_at IS NULL`,
    { akun: pasien.accountId },
  );
  expect(penerima).toMatch(/^[0-9a-f-]{36}$/);
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("HS-1: antrean dengan sisa waktu; Petugas PDP memproses, menyelesaikan, dan pasien menerima tanggapan (AC1, AC3, AC7)", async () => {
  test.setTimeout(240_000);
  r1 = await ajukan("rectification", KETERANGAN);

  await bukaAntrean(pPdp);
  const b1 = barisAntrean(pPdp).filter({ hasText: r1.nomor });
  await expect(b1).toContainText("Perbaikan");
  await expect(b1).toContainText("Diterima");
  await expect(b1).toContainText(/Sisa 2 hari 2\d jam|Sisa 3 hari/);
  // Antrean tidak memuat keterangan pemohon.
  await expect(pPdp.getByText(KETERANGAN)).toHaveCount(0);
  await cuplik(pPdp, "hak-subjek-antrean");

  await b1.getByRole("link", { name: `Buka permintaan ${r1.nomor}` }).click();
  await expect(pPdp.getByRole("heading", { level: 1, name: `Permintaan ${r1.nomor}` })).toBeVisible();
  await expect(pPdp.getByText(KETERANGAN)).toBeVisible();
  await expect(pPdp.getByText(/Masuk ulang dengan password/)).toBeVisible();
  await expect(pPdp.getByText("Pemilik akun", { exact: true })).toBeVisible();
  await cuplik(pPdp, "hak-subjek-detail-diterima");

  await pPdp.getByRole("button", { name: "Mulai proses" }).click();
  await expect(pPdp.getByText(/berstatus Diproses/)).toBeVisible();
  expect((await lihatPasien(r1.id)).status).toBe("in_progress");

  // Tanpa isian: formulir menolak di layar.
  await pPdp.getByRole("button", { name: "Selesaikan dan kirim tanggapan" }).click();
  await expect(pPdp.getByText("Pilih hasil: Selesai atau Tolak.")).toBeVisible();
  await pPdp.getByRole("radio", { name: "Selesai" }).check();
  await pPdp.getByLabel("Tanggapan kepada pasien").fill(TANGGAPAN);
  await cuplik(pPdp, "hak-subjek-detail-diproses");
  await pPdp.getByRole("button", { name: "Selesaikan dan kirim tanggapan" }).click();
  const dialog = pPdp.getByRole("alertdialog");
  await expect(dialog).toContainText("Keputusan tidak dapat diubah");
  await cuplik(pPdp, "hak-subjek-konfirmasi");
  await dialog.getByRole("button", { name: "Selesaikan permintaan" }).click();
  await expect(pPdp.getByText("Permintaan Selesai. Tanggapan tampil di aplikasi pasien.")).toBeVisible();
  await expect(pPdp.getByRole("region", { name: "Tanggapan kepada pasien" })).toContainText(TANGGAPAN);
  await expect(pPdp.getByRole("button", { name: "Mulai proses" })).toHaveCount(0);
  await cuplik(pPdp, "hak-subjek-selesai");

  const lihat = await lihatPasien(r1.id);
  expect(lihat.status).toBe("completed");
  expect(lihat.response?.text).toBe(TANGGAPAN);
  expect(lihat.stages.map((s) => s.status)).toEqual(["received", "in_progress", "completed"]);

  // Antrean bawaan tanpa r1; filter Selesai menampilkannya.
  await bukaAntrean(pPdp);
  await expect(barisAntrean(pPdp).filter({ hasText: r1.nomor })).toHaveCount(0);
  await pPdp.getByLabel("Status", { exact: true }).selectOption("completed");
  await expect(barisAntrean(pPdp).filter({ hasText: r1.nomor })).toContainText("Selesai");

  // NEGATIF: keputusan ulang atas status akhir ditolak API (409), tanggapan tidak bertambah.
  const r = await bff(pPdp, "POST", `/backoffice/v1/data-subject-requests/${r1.id}/decision`, {
    outcome: "rejected",
    reason_code: "other",
    response: "Ulang",
  });
  expect(r.status).toBe(409);
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.data_subject_request_response WHERE data_subject_request_id = :'id'", { id: r1.id })).toBe("1");
});

async function statusPemrosesanPasien(): Promise<string> {
  const r = await apiPasien("GET", "/patient/v1/consent-status", pasien.token.access);
  expect(r.status, r.teks).toBe(200);
  return (JSON.parse(r.teks) as { data: { processing_status: string } }).data.processing_status;
}

test("HS-5: pembatasan yang Selesai membatasi akun pasien sampai Petugas PDP mencabutnya (AC6)", async () => {
  test.setTimeout(240_000);
  const r5 = await ajukan("restriction", `Mohon hentikan sementara pemrosesan data saya (${PENANDA} batasi).`);
  expect(await statusPemrosesanPasien()).toBe("normal");
  await pPdp.goto(`${E2E.backoffice()}/hak-subjek/${r5.id}`);
  await expect(pPdp.getByRole("heading", { level: 1, name: `Permintaan ${r5.nomor}` })).toBeVisible();
  await pPdp.getByRole("button", { name: "Mulai proses" }).click();
  await expect(pPdp.getByText(/berstatus Diproses/)).toBeVisible();
  await expect(pPdp.getByText(/menerapkan status "Pemrosesan dibatasi" pada akun pasien/)).toBeVisible();
  await pPdp.getByRole("radio", { name: "Selesai" }).check();
  await pPdp.getByLabel("Tanggapan kepada pasien").fill(`Pemrosesan data Anda kami batasi sesuai permintaan (${PENANDA} tanggapan batasi).`);
  await pPdp.getByRole("button", { name: "Selesaikan dan kirim tanggapan" }).click();
  const dialog = pPdp.getByRole("alertdialog");
  await expect(dialog).toContainText('langsung berstatus "Pemrosesan dibatasi"');
  await dialog.getByRole("button", { name: "Selesaikan permintaan" }).click();
  await expect(pPdp.getByText(/Akun pasien kini berstatus "Pemrosesan dibatasi"/)).toBeVisible();
  const panel = pPdp.getByRole("region", { name: "Pembatasan pemrosesan" });
  await expect(panel).toContainText("Pemrosesan dibatasi");
  await expect(panel.getByRole("radio", { name: /Atas permintaan pasien/ })).toBeChecked();
  expect(await statusPemrosesanPasien()).toBe("restricted");
  await cuplik(pPdp, "hak-subjek-pembatasan-aktif");

  await panel.getByRole("button", { name: "Cabut pembatasan" }).click();
  const konfirmasi = pPdp.getByRole("alertdialog");
  await expect(konfirmasi).toContainText("kembali ke status sebelum dibatasi");
  await cuplik(pPdp, "hak-subjek-pembatasan-konfirmasi-cabut");
  await konfirmasi.getByRole("button", { name: "Cabut pembatasan" }).click();
  await expect(pPdp.getByText("Pembatasan dicabut. Status akun pasien: Normal.")).toBeVisible();
  await expect(panel).toContainText("tidak berlaku lagi");
  await expect(panel.getByRole("button", { name: "Cabut pembatasan" })).toHaveCount(0);
  expect(await statusPemrosesanPasien()).toBe("normal");
  await cuplik(pPdp, "hak-subjek-pembatasan-dicabut");

  // NEGATIF: mencabut ulang ditolak API tanpa efek.
  const ulang = await bff(pPdp, "POST", `/backoffice/v1/data-subject-requests/${r5.id}/restriction-lift`, { reason: "patient_request" });
  expect(ulang.status).toBe(409);
  expect(await statusPemrosesanPasien()).toBe("normal");

  await tungguRelayAudit();
  const pasienId = sql(E2E.dbSuperuser(), "SELECT id::text FROM app.patient WHERE account_id = :'akun'", { akun: pasien.accountId });
  const n = (aksi: string): number =>
    Number(
      sqlAudit(
        `SELECT count(*) FROM audit.audit_event WHERE event_code = 'e_13' AND action_name = :'aksi'
            AND object_type = 'patient' AND object_id = :'id' AND actor_account_id = :'aktor' AND outcome = 'success'`,
        { aksi, id: pasienId, aktor: pdpId },
      ),
    );
  expect(n("processing_restricted")).toBe(1);
  expect(n("processing_restriction_lifted")).toBe(1);
});

test("HS-2: sisa waktu 12 jam atau kurang ditandai Mendesak (AC2)", async () => {
  const r2 = await ajukan("access_copy");
  // Hanya di database sekali pakai: geser waktu pengajuan 62 jam ke belakang (sisa 10 jam), CHECK tetap berlaku.
  sql(
    E2E.dbSuperuser(),
    `SET session_replication_role = replica;
     UPDATE app.data_subject_request SET created_at = created_at - interval '62 hours', due_at = due_at - interval '62 hours',
            reauthenticated_at = reauthenticated_at - interval '62 hours' WHERE id = :'id';
     SET session_replication_role = origin;`,
    { id: r2.id },
  );
  await bukaAntrean(pPdp);
  await pPdp.getByLabel("Batas waktu").selectOption("urgent");
  const b2 = barisAntrean(pPdp).filter({ hasText: r2.nomor });
  await expect(b2).toContainText("Mendesak");
  await expect(b2).toContainText(/Sisa (9|10) jam/);
  await cuplik(pPdp, "hak-subjek-antrean-mendesak");
  await b2.getByRole("link", { name: `Buka permintaan ${r2.nomor}` }).click();
  await expect(pPdp.getByText(/Mendesak: sisa (9|10) jam menuju batas/)).toBeVisible();
  await cuplik(pPdp, "hak-subjek-detail-mendesak");
});

test("HS-3: penghapusan tidak dapat Selesai; ditolak dengan alasan dan pasien melihatnya (AC3, US-1605 AC3)", async () => {
  const r3 = await ajukan("erasure", `Hapus semua data saya (${PENANDA} hapus).`);
  await pPdp.goto(`${E2E.backoffice()}/hak-subjek/${r3.id}`);
  await expect(pPdp.getByRole("heading", { level: 1, name: `Permintaan ${r3.nomor}` })).toBeVisible();
  await pPdp.getByRole("button", { name: "Mulai proses" }).click();
  await expect(pPdp.getByText(/berstatus Diproses/)).toBeVisible();
  await expect(pPdp.getByRole("radio", { name: "Selesai" })).toBeDisabled();
  await expect(pPdp.getByText(/belum dapat dinyatakan Selesai sampai aturan retensi/)).toBeVisible();
  // NEGATIF: API juga menolak Selesai untuk penghapusan (422 erasure_blocked).
  const r = await bff(pPdp, "POST", `/backoffice/v1/data-subject-requests/${r3.id}/decision`, { outcome: "completed", response: "Sudah dihapus." });
  expect(r.status).toBe(422);
  expect(r.teks).toContain("erasure_blocked");

  await pPdp.getByRole("radio", { name: "Tolak" }).check();
  await pPdp.getByLabel("Alasan penolakan").selectOption("legal_retention_obligation");
  await pPdp.getByLabel("Tanggapan kepada pasien").fill(ALASAN);
  await cuplik(pPdp, "hak-subjek-tolak");
  await pPdp.getByRole("button", { name: "Tolak dan kirim tanggapan" }).click();
  await pPdp.getByRole("alertdialog").getByRole("button", { name: "Tolak permintaan" }).click();
  await expect(pPdp.getByText("Permintaan Ditolak. Alasan dan tanggapan tampil di aplikasi pasien.")).toBeVisible();
  await expect(pPdp.getByText("Alasan: Data wajib disimpan menurut kewajiban hukum")).toBeVisible();

  const lihat = await lihatPasien(r3.id);
  expect(lihat.status).toBe("rejected");
  expect(lihat.response?.text).toBe(ALASAN);
  expect(lihat.stages.at(-1)?.reason_code).toBe("legal_retention_obligation");
});

test("HS-4: hanya Petugas PDP; pembukaan tercatat E-05; keterangan dan tanggapan tidak masuk audit dan terenkripsi", async () => {
  await pSuper.goto(`${E2E.backoffice()}/aplikasi/pasien`);
  await expect(pSuper.getByRole("navigation", { name: "Menu" }).getByRole("link", { name: /^Hak subjek/ })).toHaveCount(0);
  await pSuper.goto(`${E2E.backoffice()}/hak-subjek`);
  await expect(pSuper.getByText("Akun Anda tidak memiliki sub-peran Petugas PDP untuk memproses permintaan hak subjek data.")).toBeVisible();
  await pSuper.goto(`${E2E.backoffice()}/hak-subjek/${r1.id}`);
  await expect(pSuper.getByText("Akun Anda tidak memiliki sub-peran Petugas PDP untuk memproses permintaan hak subjek data.")).toBeVisible();
  await expect(pSuper.getByText(KETERANGAN)).toHaveCount(0);
  for (const [metode, jalur, badan] of [
    ["GET", "/backoffice/v1/data-subject-requests", undefined],
    ["GET", "/backoffice/v1/data-subject-request-summary", undefined],
    ["GET", `/backoffice/v1/data-subject-requests/${r1.id}`, undefined],
    ["POST", `/backoffice/v1/data-subject-requests/${r1.id}/start`, undefined],
    ["POST", `/backoffice/v1/data-subject-requests/${r1.id}/decision`, { outcome: "completed", response: "x" }],
    ["POST", `/backoffice/v1/data-subject-requests/${r1.id}/restriction-lift`, { reason: "patient_request" }],
  ] as const) {
    expect((await bff(pSuper, metode, jalur, badan)).status, `${metode} ${jalur}`).toBe(403);
  }

  await tungguRelayAudit();
  const n = (kode: string, aksi: string): number =>
    Number(
      sqlAudit(
        `SELECT count(*) FROM audit.audit_event WHERE event_code = :'kode' AND action_name = :'aksi'
            AND object_type = 'data_subject_request' AND object_id = :'id' AND actor_account_id = :'aktor' AND outcome = 'success'
            AND subject_count = 1`,
        { kode, aksi, id: r1.id, aktor: pdpId },
      ),
    );
  expect(n("e_05", "data_subject_request_opened")).toBeGreaterThanOrEqual(1);
  expect(n("e_13", "data_subject_request_processing_started")).toBe(1);
  expect(n("e_13", "data_subject_request_completed")).toBe(1);
  const isiAudit = sqlAudit("SELECT coalesce(string_agg(row_to_json(e)::text, E'\\n'), '') FROM audit.audit_event e");
  expect(isiAudit.includes(PENANDA), "keterangan atau tanggapan muncul di audit").toBe(false);
  const isiApp = sql(
    E2E.dbSuperuser(),
    `SELECT coalesce(string_agg(row_to_json(r)::text, E'\\n'), '') FROM app.data_subject_request r
     UNION ALL SELECT coalesce(string_agg(row_to_json(t)::text, E'\\n'), '') FROM app.data_subject_request_response t`,
  );
  expect(isiApp.includes(PENANDA), "keterangan atau tanggapan tersimpan polos").toBe(false);
});

test("HS-6: Petugas PDP menyelesaikan dengan berkas bukti pengerjaan dan membukanya lagi (AC7)", async ({ browser }) => {
  test.setTimeout(240_000);
  const pPdp = await halamanBaru(browser, true);
  await masuk(pPdp, E2E.backoffice(), pdpAkun);
  const pasien6 = await pasienAktif(await halamanBaru(browser), "pasien-bukti-hsd", "Rina Pasien Sintetis");
  const penerima6 = sql(
    E2E.dbSuperuser(),
    `SELECT cr.id::text FROM app.care_recipient cr JOIN app.patient p ON p.id = cr.patient_id
      WHERE p.account_id = :'akun' AND cr.is_account_owner AND cr.deleted_at IS NULL`,
    { akun: pasien6.accountId },
  );
  const aju = await apiPasien("POST", "/patient/v1/data-subject-requests", pasien6.token.access, {
    request_type: "information",
    care_recipient_id: penerima6,
    detail: `Data apa saja yang disimpan tentang saya? (${PENANDA} informasi)`,
  });
  expect(aju.status, aju.teks).toBe(201);
  const r6 = (JSON.parse(aju.teks) as { data: { request_id: string; request_number: string } }).data;

  await pPdp.goto(`${E2E.backoffice()}/hak-subjek/${r6.request_id}`);
  await expect(pPdp.getByRole("heading", { level: 1, name: `Permintaan ${r6.request_number}` })).toBeVisible();
  await pPdp.getByRole("button", { name: "Mulai proses" }).click();
  await expect(pPdp.getByText(/berstatus Diproses/)).toBeVisible();
  await pPdp.getByRole("radio", { name: "Selesai" }).check();
  const tanggapan6 = `Daftar data pribadi Anda sudah kami kirim lewat surat tercatat (${PENANDA} tanggapan informasi).`;
  await pPdp.getByLabel("Tanggapan kepada pasien").fill(tanggapan6);
  const isianBukti = pPdp.getByLabel("Berkas bukti pengerjaan (opsional)");

  // NEGATIF di layar: jenis berkas di luar PDF/JPG/PNG tidak dikirim.
  await isianBukti.setInputFiles({ name: "catatan.txt", mimeType: "text/plain", buffer: Buffer.from("catatan sintetis") });
  await pPdp.getByRole("button", { name: "Selesaikan dan kirim tanggapan" }).click();
  await expect(pPdp.getByText("Berkas bukti harus PDF, JPG, atau PNG.")).toBeVisible();
  await expect(pPdp.getByRole("alertdialog")).toHaveCount(0);
  await cuplik(pPdp, "hak-subjek-bukti-galat");

  // NEGATIF API: slot milik Petugas PDP lain ditolak 422 tanpa efek.
  const lain = await buatAdmin("pdp-lain-bukti", ["privacy_officer"]);
  const slotLain = sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.upload_slot (id, expires_at, owner_account_id, bucket, object_key, allowed_mime_type, max_size_bytes)
     VALUES (gen_random_uuid(), now() + interval '10 minutes', :'akun', 'export', 'incoming/' || gen_random_uuid(), 'image/png', 5242880)
     RETURNING id::text`,
    { akun: lain.accountId },
  );
  const asing = await bff(pPdp, "POST", `/backoffice/v1/data-subject-requests/${r6.request_id}/decision`, {
    outcome: "completed",
    response: "x",
    evidence_upload_slot_id: slotLain,
  });
  expect(asing.status, asing.teks).toBe(422);
  expect(asing.teks).toContain("evidence_upload_slot_id");
  expect(sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.data_subject_request_response WHERE data_subject_request_id = :'id'", { id: r6.request_id })).toBe("0");

  // Isian unggah bergaya (TD-821): pilih, tampil nama berkas, Hapus mengosongkan, lalu pilih lagi.
  await isianBukti.setInputFiles({ name: "surat-tanggapan.png", mimeType: "image/png", buffer: pngSintetis(161) });
  await expect(pPdp.getByText("Berkas bukti harus PDF, JPG, atau PNG.")).toHaveCount(0);
  await expect(pPdp.getByText("surat-tanggapan.png", { exact: true })).toBeVisible();
  await pPdp.getByRole("button", { name: "Hapus berkas surat-tanggapan.png" }).click();
  await expect(pPdp.getByText("Belum ada berkas dipilih")).toBeVisible();
  await expect(isianBukti).toBeFocused();
  await pPdp.locator(".rs-file__tombol", { hasText: "Pilih berkas" }).waitFor();
  await isianBukti.setInputFiles({ name: "surat-tanggapan.png", mimeType: "image/png", buffer: pngSintetis(161) });
  await expect(pPdp.getByText("surat-tanggapan.png", { exact: true })).toBeVisible();
  await cuplik(pPdp, "hak-subjek-bukti-diisi");
  await pPdp.getByRole("button", { name: "Selesaikan dan kirim tanggapan" }).click();
  const dialog = pPdp.getByRole("alertdialog");
  await expect(dialog).toContainText("Berkas bukti pengerjaan ikut diunggah");
  await dialog.getByRole("button", { name: "Selesaikan permintaan" }).click();
  await expect(pPdp.getByText("Permintaan Selesai. Tanggapan tampil di aplikasi pasien.")).toBeVisible();
  const panel = pPdp.getByRole("region", { name: "Bukti pengerjaan" });
  await expect(panel).toContainText("tidak tampil ke pasien");
  await cuplik(pPdp, "hak-subjek-bukti-tersimpan");

  const berkas = sql(
    E2E.dbSuperuser(),
    `SELECT f.id::text || '|' || f.bucket || '|' || f.category || '|' || f.container_type || '|' || f.container_id::text
       FROM app.data_subject_request_response t JOIN app.stored_file f ON f.id = t.evidence_file_id
      WHERE t.data_subject_request_id = :'id'`,
    { id: r6.request_id },
  );
  const [fileId, bucket, kategori, wadah, idWadah] = berkas.split("|");
  expect([bucket, kategori, wadah, idWadah]).toEqual(["export", "data_subject_request_evidence", "data_subject_request", r6.request_id]);

  // Membuka bukti: URL bertanda tangan berumur pendek, berkas PNG yang sudah dikode ulang.
  const [halamanBukti] = await Promise.all([pPdp.context().waitForEvent("page"), panel.getByRole("button", { name: "Buka bukti" }).click()]);
  await halamanBukti.close();
  const unduh = await bff(pPdp, "POST", `/backoffice/v1/data-subject-requests/${r6.request_id}/evidence-download-url`);
  expect(unduh.status, unduh.teks).toBe(200);
  const url = (JSON.parse(unduh.teks) as { data: { url: string; mime_type: string } }).data;
  expect(url.mime_type).toBe("image/png");
  const isi = await fetch(url.url);
  expect(isi.status).toBe(200);
  expect(Buffer.from(await isi.arrayBuffer()).subarray(1, 4).toString("latin1")).toBe("PNG");

  // NEGATIF: Super Admin tidak dapat meminta slot atau membuka bukti.
  expect((await bff(pSuper, "POST", "/backoffice/v1/data-subject-request-evidence-upload-slots", { content_type: "image/png", size_bytes: 100 })).status).toBe(403);
  expect((await bff(pSuper, "POST", `/backoffice/v1/data-subject-requests/${r6.request_id}/evidence-download-url`)).status).toBe(403);

  // Pasien melihat tanggapan, tanpa apa pun tentang bukti.
  const lihat = await apiPasien("GET", `/patient/v1/data-subject-requests/${r6.request_id}`, pasien6.token.access);
  expect(lihat.status, lihat.teks).toBe(200);
  expect(lihat.teks).toContain("surat tercatat");
  expect(lihat.teks).not.toContain("evidence");
  expect(lihat.teks).not.toContain(fileId ?? "tidak-ada");

  await tungguRelayAudit();
  const dibuka = Number(
    sqlAudit(
      `SELECT count(*) FROM audit.audit_event WHERE event_code = 'e_05' AND action_name = 'stored_file_opened'
          AND object_id = :'id' AND actor_account_id = :'aktor' AND outcome = 'success' AND subject_count = 1`,
      { id: fileId ?? "", aktor: pdpId },
    ),
  );
  expect(dibuka).toBeGreaterThanOrEqual(2);
  const keputusan = sqlAudit(
    `SELECT coalesce(after_values::text, '') FROM audit.audit_event WHERE event_code = 'e_13' AND action_name = 'data_subject_request_completed'
        AND object_id = :'id'`,
    { id: r6.request_id },
  );
  expect(keputusan).toContain(fileId ?? "tidak-ada");
});
