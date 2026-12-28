// TD-1360 (dari US-1908 HR): ringkasan jumlah status undangan seluruh pesanan sebagai chip saringan di tab Peserta
// pesanan, "Perlu tindakan" (gagal kirim dan kedaluwarsa) pertama, saringan dihitung server. Ujung ke ujung di peramban
// sungguhan: HR perusahaan A melihat jumlah, menyaring Perlu tindakan, mengirim ulang satu undangan, dan jumlah server
// sesudah muat ulang sesuai; HR perusahaan B mendapat 404 tanpa jumlah atau nama peserta A (isolasi tenant ADR-028
// butir 1, KU-03); nilai saringan tidak sah 422.
//
// Dijalankan hanya lewat `bash scripts/e2e-korporat.sh korporat-undangan-ringkasan.spec.ts` (stack sekali pakai;
// KEPUTUSAN-816/820), bukan oleh vitest atau scripts/verify.sh. Skenario berurutan dan berbagi keadaan, mode serial.
// Data sintetis: perusahaan lewat alur daftar + verifikasi; peserta, pesanan Lunas, dan undangan lewat fixture SQL
// superuser (pola KEPUTUSAN-970/974/976). Proses `worker` E2E tidak diberi pengaturan undangan, jadi status undangan
// tetap seperti fixture (deterministik). Cuplikan desktop 1440 dan ponsel 390 hanya bila `E2E_CUPLIKAN=<direktori>`.

import { expect, test, type Browser, type BrowserContext, type Page } from "@playwright/test";
import { RC } from "../packages/api-client/src/amplop.ts";
import { LABEL_DOKUMEN, aktivasiDariEmail, dataPerusahaan, daftarPerusahaan, masuk, masukPertama, unggahDokumen, type DataPerusahaan } from "./lib/alur.ts";
import { bff, rc } from "./lib/bff.ts";
import { cuplik } from "./lib/cuplikan.ts";
import { buatAdmin, passwordAcak, sql, uuidv7 } from "./lib/fixture.ts";
import { buatPaket } from "./lib/katalog.ts";
import { E2E } from "./lib/lingkungan.ts";
import { akunBaru } from "./lib/mfa.ts";
import { buatGrupPeserta } from "./lib/peserta-pesanan.ts";

test.describe.configure({ mode: "serial" });

const emailTerpakai = new Set<string>();
const konteks: BrowserContext[] = [];
let perusahaanA: DataPerusahaan;
let halamanA: Page;
let halamanB: Page;
let idPesanan = "";
/** Nama peserta A urut nama (`Peserta <grup> N`). */
let nama: string[] = [];

/**
 * Rencana status undangan per peserta (urut nama): status tersimpan dan apakah batas berlakunya sudah lewat. `null` =
 * belum ada undangan. Hasil yang diharapkan: Perlu tindakan 3 (gagal kirim 2 + kedaluwarsa 1), Terkirim 1, Diterima 1,
 * Ditolak 1, Belum dikirim 1; total 7.
 */
const RENCANA: readonly ({ readonly status: string; readonly lewat: boolean } | null)[] = [
  { status: "send_failed", lewat: false },
  { status: "sent", lewat: true },
  { status: "send_failed", lewat: false },
  { status: "sent", lewat: false },
  { status: "accepted", lewat: false },
  null,
  { status: "declined", lewat: false },
];

async function konteksBaru(browser: Browser, unggah = false): Promise<Page> {
  const k = await browser.newContext({ bypassCSP: unggah, locale: "id-ID", timezoneId: "Asia/Jakarta" });
  konteks.push(k);
  return k.newPage();
}

/** Perusahaan Aktif dengan satu HR yang sudah masuk (persiapan, bukan skenario; alurnya diuji di korporat-cr021). */
async function perusahaanAktif(browser: Browser, verifikator: Page, huruf: string): Promise<{ data: DataPerusahaan; halaman: Page }> {
  const data = dataPerusahaan(huruf);
  const hr = akunBaru(data.emailHr, passwordAcak());
  const p = await konteksBaru(browser, true);
  await p.goto(`${E2E.korporat()}/daftar`);
  await daftarPerusahaan(p, data);
  await aktivasiDariEmail(p, hr, emailTerpakai);
  await masukPertama(p, E2E.korporat(), hr);
  await p.goto(`${E2E.korporat()}/verifikasi`);
  for (const [i, label] of LABEL_DOKUMEN.entries()) await unggahDokumen(p, label, 70 + i * 35);
  await verifikator.goto(`${E2E.backoffice()}/verifikasi-perusahaan`);
  await verifikator.getByRole("button", { name: `Buka pengajuan ${data.namaBadan}` }).click();
  await verifikator.getByRole("region", { name: "Detail perusahaan" }).getByRole("button", { name: "Setujui" }).click();
  await expect(verifikator.getByText("Perusahaan disetujui dan berstatus Aktif.")).toBeVisible();
  return { data, halaman: p };
}

/**
 * Undangan peserta `peserta` pesanan `idPesanan` berstatus `status` (riwayat versi 1 `queued` lalu versi 2, mengikuti
 * rantai versi database). `lewat` = batas berlaku sudah lewat. Jawaban peserta memakai akun pasien sintetis `pasien`.
 */
function undangan(peserta: string, status: string, lewat: boolean, pasien: string): void {
  sql(
    E2E.dbSuperuser(),
    `WITH i AS (
       INSERT INTO app.corporate_invitation (id, created_at, corporate_client_id, corporate_order_id, corporate_participant_id, expires_at)
       SELECT uuidv7(), now() - (CASE WHEN :'lewat' = 'ya' THEN interval '4 days' ELSE interval '1 hour' END),
              corporate_client_id, corporate_order_id, corporate_participant_id,
              now() + (CASE WHEN :'lewat' = 'ya' THEN interval '-1 day' ELSE interval '71 hours' END)
         FROM app.corporate_order_participant
        WHERE corporate_order_id = :'pesanan'::uuid AND corporate_participant_id = :'peserta'::uuid
       RETURNING id, corporate_client_id, corporate_order_id, corporate_participant_id),
     e1 AS (
       INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, to_status, actor_type, correlation_id)
       SELECT uuidv7(), id, 1, 'queued', 'system', uuidv7() FROM i RETURNING corporate_invitation_id)
     INSERT INTO app.corporate_invitation_state
         (corporate_invitation_id, status, version, corporate_client_id, corporate_order_id, corporate_participant_id)
       SELECT i.id, 'queued', 1, i.corporate_client_id, i.corporate_order_id, i.corporate_participant_id FROM i JOIN e1 ON e1.corporate_invitation_id = i.id;
     INSERT INTO app.corporate_invitation_status_event
         (id, corporate_invitation_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id)
       SELECT uuidv7(), s.corporate_invitation_id, 2, 'queued', :'status',
              CASE WHEN :'status' IN ('accepted', 'declined') THEN 'patient' ELSE 'system' END,
              CASE WHEN :'status' IN ('accepted', 'declined') THEN :'pasien'::uuid END, uuidv7()
         FROM app.corporate_invitation_state s
        WHERE s.corporate_order_id = :'pesanan'::uuid AND s.corporate_participant_id = :'peserta'::uuid AND s.status = 'queued';
     UPDATE app.corporate_invitation_state SET status = :'status', version = 2, updated_at = now()
      WHERE corporate_order_id = :'pesanan'::uuid AND corporate_participant_id = :'peserta'::uuid AND status = 'queued';`,
    { pesanan: idPesanan, peserta, status, lewat: lewat ? "ya" : "tidak", pasien },
  );
}

/** Pesanan Lunas (menunggu jadwal) berisi snapshot semua `peserta` (satu perusahaan), riwayat versi 1-2. */
function pesananLunas(peserta: readonly string[]): string {
  const paket = buatPaket({ awalan: "Ringkas", hargaRekanan: 100_000, marginBp: null, min: 1, maks: 100, onsite: false });
  const pesanan = uuidv7();
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.corporate_order (id, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count)
       SELECT :'pesanan'::uuid, p.corporate_client_id, o.id, o.partner_id, 'partner_site', :'n'::int
         FROM app.corporate_participant p, app.partner_service_offer o
        WHERE p.id = (string_to_array(:'peserta', ','))[1]::uuid AND o.id = :'penawaran'::uuid;
     INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, to_status, actor_type, correlation_id)
       VALUES (uuidv7(), :'pesanan'::uuid, 1, 'awaiting_payment', 'system', uuidv7());
     INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id)
       SELECT :'pesanan'::uuid, 'awaiting_payment', 1, corporate_client_id FROM app.corporate_order WHERE id = :'pesanan'::uuid;
     INSERT INTO app.corporate_order_participant
         (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date)
       SELECT uuidv7(), :'pesanan'::uuid, p.corporate_client_id, p.id, p.full_name, p.email, p.birth_date
         FROM app.corporate_participant p WHERE p.id = ANY (string_to_array(:'peserta', ',')::uuid[]);
     INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, correlation_id)
       VALUES (uuidv7(), :'pesanan'::uuid, 2, 'awaiting_payment', 'paid_awaiting_schedule', 'system', uuidv7());
     UPDATE app.corporate_order_state SET status = 'paid_awaiting_schedule', version = 2 WHERE corporate_order_id = :'pesanan'::uuid;`,
    { pesanan, peserta: peserta.join(","), n: String(peserta.length), penawaran: paket.idPaket },
  );
  return pesanan;
}

const grupChip = (p: Page) => p.getByRole("group", { name: "Saring peserta menurut status undangan" });

test.beforeAll(async ({ browser }) => {
  test.setTimeout(900_000);
  const verifikator = await buatAdmin("verifikator-undangan-ringkasan", ["verifier"]);
  const vp = await konteksBaru(browser);
  await masuk(vp, E2E.backoffice(), verifikator.akun);
  const a = await perusahaanAktif(browser, vp, "W");
  perusahaanA = a.data;
  halamanA = a.halaman;
  halamanB = (await perusahaanAktif(browser, vp, "X")).halaman;

  // Pesanan A Lunas (menunggu jadwal) dengan tujuh peserta beku, lalu undangan sesuai RENCANA. Pesanan immutable, jadi
  // jumlah peserta ditetapkan saat INSERT (pola `pesananBerisiPeserta`, untuk banyak peserta).
  const grup = buatGrupPeserta(perusahaanA.nib, perusahaanA.emailHr, "Undangan Ringkas", RENCANA.length);
  idPesanan = pesananLunas(grup.peserta);
  const pasien = sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at)
       VALUES (uuidv7(), 'patient', 'pasien', 'pasien-ringkasan-' || md5(random()::text), 'e2e-' || md5(random()::text) || '@example.com', 'active', now())
     RETURNING id::text`,
  );
  const urut = sql(
    E2E.dbSuperuser(),
    "SELECT corporate_participant_id::text || '|' || full_name FROM app.corporate_order_participant WHERE corporate_order_id = :'pesanan'::uuid ORDER BY lower(full_name), corporate_participant_id",
    { pesanan: idPesanan },
  )
    .split("\n")
    .map((b) => b.split("|"));
  expect(urut).toHaveLength(RENCANA.length);
  nama = urut.map(([, n]) => n ?? "");
  for (const [i, r] of RENCANA.entries()) {
    const id = urut[i]?.[0] ?? "";
    if (r !== null) undangan(id, r.status, r.lewat, pasien);
  }
});

test.afterAll(async () => {
  for (const k of konteks) await k.close().catch(() => undefined);
});

test("UR-1: tab Peserta menampilkan ringkasan seluruh pesanan sebagai chip bersimbol, Perlu tindakan pertama (TD-1360)", async () => {
  await halamanA.goto(`${E2E.korporat()}/pesanan/${idPesanan}/peserta`);
  const chip = grupChip(halamanA).getByRole("button");
  await expect(chip.first()).toHaveAccessibleName("Perlu tindakan 3 peserta");
  await expect(chip.nth(1)).toHaveAccessibleName("Semua 7 peserta");
  await expect(chip.nth(1)).toHaveAttribute("aria-pressed", "true");
  for (const n of ["Gagal kirim 2 peserta", "Kedaluwarsa 1 peserta", "Terkirim 1 peserta", "Diterima 1 peserta", "Ditolak 1 peserta", "Belum dikirim 1 peserta"]) {
    await expect(grupChip(halamanA).getByRole("button", { name: n })).toBeVisible();
  }
  // Status nol (Menunggu dikirim, Tanpa email, Dibatalkan) tidak ditampilkan supaya ringkas.
  await expect(grupChip(halamanA).getByRole("button", { name: /^Menunggu dikirim/ })).toHaveCount(0);
  await expect(chip.first()).toContainText("!");
  await expect(halamanA.getByText("Menampilkan 7 dari 7 peserta")).toBeVisible();
  await cuplik(halamanA, "ur-01-ringkasan-undangan");
});

test("UR-2: Perlu tindakan menyaring di server; kirim ulang mengurangi Perlu tindakan dan jumlah server sesudah muat ulang sama", async () => {
  await grupChip(halamanA).getByRole("button", { name: "Perlu tindakan 3 peserta" }).click();
  await expect(halamanA.getByText("Menampilkan 3 dari 3 peserta · Perlu tindakan")).toBeVisible();
  const baris = halamanA.getByRole("table", { name: "Peserta pesanan" }).getByRole("row");
  await expect(baris).toHaveCount(4); // kepala + 3 peserta
  for (const i of [0, 1, 2]) await expect(halamanA.getByRole("rowheader", { name: new RegExp(nama[i] ?? "-") })).toBeVisible();
  await expect(halamanA.getByRole("rowheader", { name: new RegExp(nama[3] ?? "-") })).toHaveCount(0);
  await cuplik(halamanA, "ur-02-perlu-tindakan");

  await halamanA.getByRole("button", { name: `Kirim ulang untuk ${nama[0] ?? ""}` }).click();
  await expect(halamanA.getByText("Undangan sedang dikirim")).toBeVisible();
  await expect(grupChip(halamanA).getByRole("button", { name: "Perlu tindakan 2 peserta" })).toBeVisible();
  await expect(grupChip(halamanA).getByRole("button", { name: "Menunggu dikirim 1 peserta" })).toBeVisible();

  await halamanA.reload();
  await expect(grupChip(halamanA).getByRole("button", { name: "Perlu tindakan 2 peserta" })).toBeVisible();
  const r = await bff(halamanA, "GET", `/v1/corporate/orders/${idPesanan}/participants?invitation_status=needs_action`);
  expect(r.status, r.teks).toBe(200);
  const d = (JSON.parse(r.teks) as { data: { items: { full_name: string }[]; invitation_counts: Record<string, number> } }).data;
  expect(d.items.map((i) => i.full_name)).toEqual([nama[1], nama[2]]);
  expect(d.invitation_counts).toMatchObject({ total: 7, needs_action: 2, send_failed: 1, expired: 1, queued: 1, sent: 1, accepted: 1, declined: 1, not_sent: 1 });
  // TD-2762: jumlah hanya di halaman pertama; halaman lanjutan (cursor) tanpa jumlah, butirnya tetap ada.
  const r1 = await bff(halamanA, "GET", `/v1/corporate/orders/${idPesanan}/participants?limit=2`);
  expect(r1.status, r1.teks).toBe(200);
  const d1 = (JSON.parse(r1.teks) as { data: { next_cursor: string | null; invitation_counts?: Record<string, number> } }).data;
  expect(d1.invitation_counts?.["total"]).toBe(7);
  expect(d1.next_cursor).not.toBeNull();
  const r2 = await bff(halamanA, "GET", `/v1/corporate/orders/${idPesanan}/participants?limit=2&cursor=${encodeURIComponent(d1.next_cursor ?? "")}`);
  expect(r2.status, r2.teks).toBe(200);
  const d2 = (JSON.parse(r2.teks) as { data: { items: unknown[] } & Record<string, unknown> }).data;
  expect(d2.items).toHaveLength(2);
  expect(d2).not.toHaveProperty("invitation_counts");
});

test("UR-3: negatif: HR perusahaan lain 404 tanpa jumlah atau nama peserta; saringan tidak sah 422", async () => {
  for (const q of ["", "?invitation_status=needs_action", "?invitation_status=bukan_status"]) {
    const r = await bff(halamanB, "GET", `/v1/corporate/orders/${idPesanan}/participants${q}`);
    expect(r.status, q).toBe(404);
    expect(rc(r.teks)).toBe(RC.tidakDitemukan);
    expect(r.teks).not.toContain("invitation_counts");
    for (const n of nama) expect(r.teks).not.toContain(n);
  }
  await halamanB.goto(`${E2E.korporat()}/pesanan/${idPesanan}/peserta`);
  await expect(halamanB.getByRole("heading", { level: 1, name: "Data tidak ditemukan" })).toBeVisible();
  await expect(grupChip(halamanB)).toHaveCount(0);

  const salah = await bff(halamanA, "GET", `/v1/corporate/orders/${idPesanan}/participants?invitation_status=bukan_status`);
  expect(salah.status).toBe(422);
  expect(rc(salah.teks)).toBe(RC.dataTidakValid);
});
