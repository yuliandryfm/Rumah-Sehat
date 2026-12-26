import type { Metadata } from "next";
import { LayarBukanKeuangan } from "../../../komponen/tindak-lanjut-refund/LayarBukanKeuangan.tsx";
import { TindakLanjutRefund } from "../../../komponen/tindak-lanjut-refund/TindakLanjutRefund.tsx";
import { profilSesi } from "../../../lib/server/profil.ts";
import { wajibSesi } from "../../../lib/server/sesi.ts";
import { bolehKeuangan } from "../../../lib/tindak-lanjut-refund/akses.ts";

export const metadata: Metadata = { title: "Tindak lanjut refund" };

/**
 * Tindak lanjut Keuangan atas refund pasien Gagal dan Perlu dicek (TD-2060). Sub-peran dari profil
 * `GET /backoffice/v1/me` (token di server): selain Keuangan tidak menerima layar data. Otorisasi tetap di API Rust.
 */
export default async function HalamanTindakLanjutRefund() {
  const { csrfToken, sesi } = await wajibSesi();
  const profil = await profilSesi(sesi);
  if (!bolehKeuangan(profil)) return <LayarBukanKeuangan judul="Tindak lanjut refund" />;
  return <TindakLanjutRefund csrfToken={csrfToken} />;
}
