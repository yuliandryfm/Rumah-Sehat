import { KeamananAkun, hasilDariQuery } from "../../../komponen/akun/KeamananAkun.tsx";
import { profilSesiPermintaan } from "../../../lib/server/profil.ts";

/**
 * Keamanan akun (US-103 AC6 realm `admin`, F1-T79): titik masuk ubah password untuk setiap admin. Profil dari
 * `GET /backoffice/v1/me` yang sudah diambil tata letak (cache per permintaan); `account_action` dipasang BFF saat
 * kembali dari Keycloak dan hanya menentukan pesan.
 */
export default async function HalamanKeamananAkun({
  searchParams,
}: {
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}) {
  const q = await searchParams;
  const profil = await profilSesiPermintaan();
  return <KeamananAkun profil={profil} hasil={hasilDariQuery(q["account_action"])} />;
}
