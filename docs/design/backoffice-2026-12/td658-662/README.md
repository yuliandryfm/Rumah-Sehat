# TD-658 dan TD-662: cuplikan sebelum dan sesudah (2026-12-12)

Cuplikan Playwright (image resmi v1.65.2, Chromium) dari `web/e2e/backoffice-navigasi-tab.spec.ts` (NT-1) dan
`web/e2e/backoffice-konten-pratinjau.spec.ts` (KP-1), dijalankan dengan `E2E_CUPLIKAN=<dir> bash scripts/e2e-korporat.sh ...`.
`sebelum-*` dari kode basis `d0d65e92`, `sesudah-*` dari perubahan ini. Akun admin sintetis sekali pakai.

**TD-658, tab menu terpotong.** `td658-<peran>-<lebar>.png` = pita atas. Verifikator punya 8 menu, staf Verifikator +
Keuangan 13 menu. Sebelum: di 1280 dan 1366 px tab terakhir terpotong atau tersembunyi di gulir mendatar tanpa
penanda, juga di ponsel (390, 320). Sesudah: tab yang tidak muat pindah ke tombol "Lainnya" (pola prioritas + Lainnya,
disclosure `aria-expanded`); `*-lainnya.png` memperlihatkan panelnya terbuka. Di 1920 px semua tab muat tanpa Lainnya.
Tinggi tab 40 px (desktop) dan 44 px (ponsel); sebelumnya 36 dan 32 px.

**TD-662, pratinjau CMS tanpa gaya situs.** `td662-pratinjau-<desktop|ponsel>.png` = iframe pratinjau. Sebelum: gaya
bawaan peramban (serif, margin bawaan). Sesudah: stylesheet same-origin `/pratinjau-situs.css` (token + aturan artikel
situs) di bawah CSP backoffice yang sama (tanpa `'unsafe-inline'`). Font merek situs tidak dimuat di iframe beroriginal
buram (permintaan font lintas origin butuh CORS), jadi tampil dengan cadangan font sistem yang sama seperti situs saat
font gagal dimuat; di image Playwright font sistem tidak punya huruf tebal.
