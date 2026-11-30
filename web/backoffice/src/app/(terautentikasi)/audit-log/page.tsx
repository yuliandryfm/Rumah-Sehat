import { PanelAuditLog } from "../../../komponen/audit/PanelAuditLog.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export default async function HalamanAuditLog() {
  const { csrfToken } = await wajibSesi();
  return <PanelAuditLog csrfToken={csrfToken} />;
}
