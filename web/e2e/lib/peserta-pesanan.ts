// CR-051 P4: fixture peserta dan grup untuk wizard pesanan E2E. Data sintetis (nama "Peserta <grup> N", email
// `@example.com`, tanpa NIK) dibuat lewat SQL superuser database uji (pola KEPUTUSAN-970/974/976), milik perusahaan dengan
// NIB `nib` dan dibuat oleh HR `emailHr`. ID memakai `uuidv7()` bawaan PostgreSQL 18.

import { expect, type Page } from "@playwright/test";
import { sql, uuidv7 } from "./fixture.ts";
import { buatPaket } from "./katalog.ts";
import { E2E } from "./lingkungan.ts";

export interface GrupUji {
  readonly id: string;
  readonly nama: string;
  /** ID peserta anggota, urut pembuatan. */
  readonly peserta: readonly string[];
}

/** Grup baru `nama` berisi `jumlah` peserta baru perusahaan `nib`. */
export function buatGrupPeserta(nib: string, emailHr: string, nama: string, jumlah: number): GrupUji {
  const keluar = sql(
    E2E.dbSuperuser(),
    `WITH c AS (SELECT id FROM app.corporate_client WHERE nib = :'nib' AND deleted_at IS NULL),
          a AS (SELECT id FROM app.account WHERE email = :'email' AND status = 'active'),
          g AS (INSERT INTO app.corporate_participant_group (id, created_by, updated_by, corporate_client_id, name)
                SELECT uuidv7(), a.id, a.id, c.id, :'nama' FROM a, c RETURNING id, corporate_client_id, created_by),
          p AS (INSERT INTO app.corporate_participant (id, created_by, updated_by, corporate_client_id, full_name, email, birth_date)
                SELECT uuidv7(), g.created_by, g.created_by, g.corporate_client_id, 'Peserta ' || :'nama' || ' ' || n,
                       'e2e-' || md5(random()::text) || '@example.com', DATE '1990-01-01'
                  FROM g, generate_series(1, :'jumlah'::int) n RETURNING id, corporate_client_id, created_by),
          m AS (INSERT INTO app.corporate_participant_group_member
                  (id, created_by, updated_by, corporate_client_id, corporate_participant_group_id, corporate_participant_id)
                SELECT uuidv7(), p.created_by, p.created_by, p.corporate_client_id, g.id, p.id FROM g, p RETURNING corporate_participant_id)
     SELECT g.id::text FROM g UNION ALL SELECT corporate_participant_id::text FROM m`,
    { nib, email: emailHr, nama, jumlah: String(jumlah) },
  )
    .split("\n")
    .filter((s) => s !== "");
  const [id, ...peserta] = keluar;
  if (id === undefined || peserta.length !== jumlah) throw new Error("fixture grup peserta gagal dibuat");
  return { id, nama, peserta };
}

/** Peserta `idPeserta` (perusahaan yang sama) ditambahkan ke grup `idGrup`. */
export function tambahAnggota(idGrup: string, idPeserta: string): void {
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.corporate_participant_group_member
       (id, created_by, updated_by, corporate_client_id, corporate_participant_group_id, corporate_participant_id)
     SELECT uuidv7(), g.created_by, g.created_by, g.corporate_client_id, g.id, :'peserta'::uuid
       FROM app.corporate_participant_group g WHERE g.id = :'grup'::uuid`,
    { grup: idGrup, peserta: idPeserta },
  );
}

/** Langkah 3 wizard: pilih tepat grup `nama` (grup lain dilepas). */
export async function pilihGrup(p: Page, nama: readonly string[]): Promise<void> {
  const kotak = p.getByRole("group", { name: "Pilih peserta" }).getByRole("checkbox");
  for (const k of await kotak.all()) {
    const label = (await k.locator("xpath=..").innerText()).trim();
    const mau = nama.some((n) => label.startsWith(n));
    if ((await k.isChecked()) !== mau && (await k.isEnabled())) await k.setChecked(mau);
  }
  for (const n of nama) await expect(p.getByRole("checkbox", { name: new RegExp(`^${n}`) })).toBeChecked();
}

/** Angka "Peserta terpilih" di langkah 3 sesudah pratinjau dimuat. */
export function jumlahTerpilih(p: Page) {
  return p.locator(".kp-jumlah-terpilih__angka strong");
}

/**
 * Pesanan perusahaan pemilik peserta `idPeserta` berstatus `status` (`awaiting_payment`, `paid_awaiting_schedule`,
 * `scheduled`, `completed`, `cancelled`) dengan snapshot yang memuat peserta itu (US-1918 AC10). Langsung ke tabel lewat
 * SQL superuser (pola KEPUTUSAN-970/974/976): alur wizard dan pembayaran diuji di spesifikasi lain. Rekanan dan
 * pilihan layanan sintetis baru per pesanan.
 */
export function pesananBerisiPeserta(idPeserta: string, status: string): string {
  const paket = buatPaket({ awalan: "Hitung", hargaRekanan: 100_000, marginBp: null, min: 1, maks: 100, onsite: false });
  const pesanan = uuidv7();
  sql(
    E2E.dbSuperuser(),
    `INSERT INTO app.corporate_order (id, corporate_client_id, partner_service_offer_id, partner_id, location_kind, participant_count)
       SELECT :'pesanan'::uuid, p.corporate_client_id, o.id, o.partner_id, 'partner_site', 1
         FROM app.corporate_participant p, app.partner_service_offer o
        WHERE p.id = :'peserta'::uuid AND o.id = :'penawaran'::uuid;
     INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, to_status, actor_type, correlation_id)
       VALUES (uuidv7(), :'pesanan'::uuid, 1, 'awaiting_payment', 'system', uuidv7());
     INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id)
       SELECT :'pesanan'::uuid, 'awaiting_payment', 1, corporate_client_id FROM app.corporate_order WHERE id = :'pesanan'::uuid;
     INSERT INTO app.corporate_order_participant
         (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date)
       SELECT uuidv7(), :'pesanan'::uuid, p.corporate_client_id, p.id, p.full_name, p.email, p.birth_date
         FROM app.corporate_participant p WHERE p.id = :'peserta'::uuid;`,
    { pesanan, peserta: idPeserta, penawaran: paket.idPaket },
  );
  if (status !== "awaiting_payment") {
    sql(
      E2E.dbSuperuser(),
      `INSERT INTO app.corporate_order_status_event (id, corporate_order_id, version, from_status, to_status, actor_type, correlation_id)
         VALUES (uuidv7(), :'pesanan'::uuid, 2, 'awaiting_payment', :'status', 'system', uuidv7());
       UPDATE app.corporate_order_state SET status = :'status', version = 2 WHERE corporate_order_id = :'pesanan'::uuid;`,
      { pesanan, status },
    );
  }
  return pesanan;
}

/** Jumlah baris snapshot pesanan yang memuat peserta `idPeserta` (semua status). */
export function jumlahSnapshotPeserta(idPeserta: string): number {
  return Number(
    sql(E2E.dbSuperuser(), "SELECT count(*) FROM app.corporate_order_participant WHERE corporate_participant_id = :'peserta'::uuid", {
      peserta: idPeserta,
    }),
  );
}
