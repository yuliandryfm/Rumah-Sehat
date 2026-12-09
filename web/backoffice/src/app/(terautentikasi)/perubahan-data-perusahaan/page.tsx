import { PanelDataPerusahaan } from "../../../komponen/data-perusahaan/PanelDataPerusahaan.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export default async function HalamanPerubahanDataPerusahaan() {
  const { csrfToken } = await wajibSesi();
  return <PanelDataPerusahaan csrfToken={csrfToken} />;
}
