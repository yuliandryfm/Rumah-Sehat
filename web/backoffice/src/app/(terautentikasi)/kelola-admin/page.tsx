import { PanelKelolaAdmin } from "../../../komponen/admin/PanelKelolaAdmin.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export default async function HalamanKelolaAdmin() {
  const { csrfToken } = await wajibSesi();
  return <PanelKelolaAdmin csrfToken={csrfToken} />;
}
