import { cache } from "react";
import { ambilKlienKonten } from "./index.ts";
import { selesaikanTeks, TEKS_BAWAAN, type TeksSitus } from "./teks-situs.ts";
import type { KlienKonten } from "./tipe.ts";

/**
 * Teks situs untuk satu permintaan (hanya di server). Kegagalan apa pun (env belum diatur, backend tidak
 * terjangkau, bentuk respons salah) menghasilkan teks bawaan: teks pemasaran tidak boleh membuat halaman galat
 * atau kosong (CR-043).
 */
export async function teksDariKlien(klien: KlienKonten): Promise<TeksSitus> {
  try {
    return selesaikanTeks(await klien.teksSitus());
  } catch {
    return TEKS_BAWAAN;
  }
}

/** Satu pengambilan per permintaan (dedupe antara tata letak dan halaman). */
export const ambilTeksSitus = cache(async (): Promise<TeksSitus> => {
  try {
    return await teksDariKlien(ambilKlienKonten());
  } catch {
    return TEKS_BAWAAN;
  }
});
