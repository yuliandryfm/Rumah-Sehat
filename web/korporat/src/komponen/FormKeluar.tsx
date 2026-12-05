"use client";

import { Button } from "@rs/ui";
import { hapusNiat, penyimpananSesi } from "../lib/pemulihan/niat.ts";

/**
 * Keluar = formulir POST biasa dengan field `csrf_token` (tanpa JavaScript tetap berfungsi). Saat dikirim, niat
 * jawaban rekan pemulihan yang tertunda dihapus dari `sessionStorage` (review keamanan A32-T15 S-07).
 */
export function FormKeluar({ csrfToken }: { csrfToken: string }) {
  return (
    <form
      method="post"
      action="/auth/logout"
      onSubmit={() => {
        hapusNiat(penyimpananSesi());
      }}
    >
      <input type="hidden" name="csrf_token" value={csrfToken} />
      <Button type="submit" variant="secondary">
        Keluar
      </Button>
    </form>
  );
}
