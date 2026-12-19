import "@rs/bff-auth/session-dialog.css";
import { SessionTimeoutWarning } from "@rs/bff-auth/client";
import type { ReactNode } from "react";
import { KerangkaBackoffice } from "../../komponen/KerangkaBackoffice.tsx";
import { profilSesiPermintaan } from "../../lib/server/profil.ts";
import { sesiPermintaan } from "../../lib/server/sesi.ts";

/**
 * Semua halaman di grup ini butuh sesi BFF; tanpa sesi → login. Dialog batas sesi (KEPUTUSAN-170) dipasang di sini.
 * Profil (email dan sub-peran) dari `GET /backoffice/v1/me` menentukan menu (TD-89(a)); gagal → `null`, hanya menu
 * untuk semua admin (KEPUTUSAN-621). Menu hanya tampilan; otorisasi tetap di API Rust (ADR-012).
 */
export default async function LayoutTerautentikasi({ children }: { children: ReactNode }) {
  const { csrfToken } = await sesiPermintaan();
  const profil = await profilSesiPermintaan();
  return (
    <>
      <KerangkaBackoffice profil={profil} csrfToken={csrfToken}>
        {children}
      </KerangkaBackoffice>
      <SessionTimeoutWarning />
    </>
  );
}
