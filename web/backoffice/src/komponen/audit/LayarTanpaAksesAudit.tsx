import { Alert } from "@rs/ui";
import { Halaman } from "../Halaman.tsx";

/** API menjawab 403 untuk akun selain Auditor dan Super Admin (US-1502 AC3): tidak ada data yang ditampilkan. */
export function LayarTanpaAksesAudit() {
  return (
    <Halaman judul="Audit log">
      <Alert variant="warning" title="Tidak ada akses">
        Akun Anda bukan Auditor atau Super Admin, jadi tidak dapat membuka Audit Log.
      </Alert>
    </Halaman>
  );
}
