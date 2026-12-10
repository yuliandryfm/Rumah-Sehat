# Cuplikan penuntasan Back Office (2026-12-10)

Cuplikan desktop (1440 px) dan ponsel (390 px) dari E2E perilaku dengan backend sungguhan dan data sintetis
(`E2E_CUPLIKAN=<direktori> bash scripts/e2e-korporat.sh <spec>`). Tidak ada perubahan tata letak di penuntasan ini;
cuplikan menjadi bukti tampilan layar yang diuji.

| Berkas | Spec dan skenario | Story |
| --- | --- | --- |
| `audit-log-tanpa-akses-*` | `web/e2e/backoffice-audit-log.spec.ts` AL-1 | US-1502 AC3 |
| `audit-log-filter-*` | AL-2 (gabungan filter) | US-1502 AC1 |
| `audit-log-detail-*` | AL-4 (detail E-11, NIK staf hanya nama field) | US-1502 AC2 |
| `audit-log-super-admin-*` | AL-5 (Super Admin tanpa tombol Ekspor CSV) | US-1502 AC1, US-1503 AC2 |
| `audit-log-ekspor-*` | AL-6 (Auditor dengan tombol Ekspor CSV) | US-1503 AC1 |
| `keluhan-antrean-*` | `web/e2e/backoffice-keluhan.spec.ts` KL-1 | US-1104 AC1 |
| `keluhan-tiket-baru-*`, `keluhan-tiket-selesai-*` | KL-1 (ubah status, riwayat) | US-1104 AC1 |
| `keluhan-penerusan-nonaktif-*` | KL-3 (penerusan belum diaktifkan) | US-1104 AC2 (bertahap) |
| `verifikasi-antrean-*` | `web/e2e/backoffice-verifikasi.spec.ts` VI-1 (NIK termasking) | US-201 AC1 |

Font memakai font aplikasi apa adanya (tanpa penggantian gaya inline, CSP production berlaku).
