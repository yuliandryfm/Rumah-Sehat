/**
 * Menyambung halaman berikutnya dari daftar ber-kursor ("Muat lagi") ke butir yang sudah tampil (TD-2321).
 *
 * Dengan kursor keyset, peserta yang sudah tampil di bagian terdaftar lalu dihapus atau dianonimkan di tengah
 * penelusuran muncul lagi di halaman berikutnya (bagian "Peserta tidak lagi terdaftar", tanpa nama). Butir lama
 * yang kuncinya muncul lagi di halaman baru dibuang supaya satu peserta tidak tampil dua kali (dan kunci React
 * tidak bentrok); yang dipertahankan adalah keadaan terbaru dari server. Urutan butir lain tidak berubah. Kalau
 * halaman baru sendiri memuat kunci ganda, yang terakhir dipakai.
 */
export function gabungHalaman<T>(lama: readonly T[], baru: readonly T[], kunci: (butir: T) => string): T[] {
  const posisiTerakhir = new Map<string, number>();
  baru.forEach((b, i) => posisiTerakhir.set(kunci(b), i));
  return [...lama.filter((b) => !posisiTerakhir.has(kunci(b))), ...baru.filter((b, i) => posisiTerakhir.get(kunci(b)) === i)];
}
