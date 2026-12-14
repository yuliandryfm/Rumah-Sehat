import { PanelAkunPasien } from "../../../komponen/akun-pasien/PanelAkunPasien.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export default async function HalamanAkunPasien() {
  const { csrfToken } = await wajibSesi();
  return <PanelAkunPasien csrfToken={csrfToken} />;
}
