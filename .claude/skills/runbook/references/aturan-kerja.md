# Aturan Kerja: Ketelitian Berjenjang dan Efisiensi

Berlaku di setiap tahap dan di kedua mode, bersama `anti-halu.md`. Aturan ini **tidak melonggarkan** anti-halu: setiap klaim substantif tetap wajib bersumber. Yang diatur di sini adalah seberapa dalam pemeriksaan dilakukan, kapan riset dilakukan, model apa yang dipakai, dan kapan hasil di-commit dan di-push.

Asal aturan: pelajaran proyek sebelumnya, ketika fact-checker terlalu banyak memeriksa hal kosmetik, riset terlalu mendalam, model terlalu besar untuk pekerjaan ringan, dan hasil kerja terlalu lama hanya tersimpan di laptop. Kalau user proyek ini memberi arahan lain, catat di catatan wawancara dan sesuaikan berkas ini lewat change request.

## 1. Ketelitian berjenjang

Orkestrator menetapkan tingkat setiap tahap, bagian, atau task di awal, dan menuliskannya di instruksi subagent. Kalau ragu, naikkan satu tingkat. Daftar modul kritis per proyek ditetapkan di Tahap 4 (arsitektur) dan dicatat di `CLAUDE.md`.

| Tingkat | Cakupan | Perlakuan |
| --- | --- | --- |
| **T1 Kritis** | Alur uang dan saldo, kalkulasi harga/tarif yang diatur, persediaan atau ledger, audit trail, autentikasi/otorisasi/isolasi data antar-tenant, retensi dan penghapusan data, migrasi skema, keamanan, data pribadi, keputusan arsitektur | Review penuh oleh subagent yang relevan (DBA, security, code-reviewer). Test wajib, termasuk skenario negatif. Fact-check atas semua klaim substantif. Maksimal 2 putaran perbaikan, lalu kondisi berhenti |
| **T2 Standar** | Fitur bisnis lain, dokumen perencanaan, ADR non-kritis, design guideline, test plan | Satu reviewer yang relevan ditambah fact-check substantif. Catatan non-blokir dicatat dan tidak memicu putaran review baru |
| **T3 Ringan** | Teks UI, format, merapikan dokumen, catatan perubahan, penomoran register, polesan visual wireframe | Cek mandiri oleh pelaksana ditambah pemeriksaan mesin (lint, `scripts/verify.sh` bila ada). Tanpa putaran review khusus |

## 1a. Pelonggaran review Tahap 8 (KEPUTUSAN-1210)

Berlaku sejak 2026-12-06 untuk paket development Tahap 8 dan menggantikan perlakuan T1 di §1 untuk review per paket. Keamanan mendalam divalidasi di gate fase dan oleh pentester sebelum rilis `[USER]`.

1. Tidak ada review keamanan per paket. Satu review keamanan dijalankan di gate fase, lalu pentester sebelum rilis.
2. Per paket cukup satu `code-reviewer`, dengan fokus: sesuai AC dan kebutuhan bisnis, logika benar, bebas bug, dan test menguji perilaku (termasuk skenario negatif logika bisnis). Gaya, rumusan dokumen, dan saran tidak dibahas.
3. Review DBA hanya bila paket membawa file migrasi.
4. Hanya temuan BLOKIR (bug atau logika salah) yang diperbaiki sebelum merge. Catatan non-blokir dicatat sebagai TD dan tidak memicu putaran baru.
5. Tanpa re-review setelah perbaikan. Orkestrator memastikan blokir tertutup dan `scripts/verify.sh` hijau, lalu merge.
6. Dokumen seperlunya: KEPUTUSAN hanya untuk keputusan nyata; tidak ada commit tambahan sekadar mencatat hash.
7. Gerbang e2e Keycloak manual tidak menahan merge; butirnya dipindah ke checklist pra-rilis untuk pentester.

Cek rujukan register per paket memakai `python3 -I scripts/cek-rujukan.py <basis> [<ujung>]` sebagai pengganti fact-checker per paket; fact-check penuh hanya di gate.

Tetap berlaku tanpa pengecualian: hanya commit hijau (`scripts/verify.sh`), test negatif untuk logika bisnis, tanpa fakta karangan, dan keputusan bisnis dibawa ke user.

## 1b. Pemangkasan alur Tahap 8 (KEPUTUSAN-1211)

Berlaku sejak 2026-12-06 bersama §1a `[USER]`:

1. CI hanya berjalan untuk push ke `main` (plus pull request ke `main`, jadwal harian, `workflow_dispatch`). Push ke `tahap-08-fase-1` tidak lagi menunggu CI. `main` diperbarui fast-forward dari commit yang hijau lokal; bila CI di `main` merah, perbaikan jadi prioritas pertama.
2. Verify sekali per paket: developer menjalankan test terarah selama bekerja, tidak commit sebelum review, dan code-reviewer membaca diff yang belum di-commit di worktree developer. Setelah BLOKIR (bila ada) diperbaiki, developer membuat satu commit; hook menjalankan `scripts/verify.sh`.
3. Merge tanpa verify ulang bila memungkinkan: sebelum commit, developer me-rebase/mendasarkan worktree pada ujung `tahap-08-fase-1` terbaru, sehingga orkestrator cukup `git merge --ff-only` (tanpa commit merge, hook tidak perlu jalan ulang). Bila ujung sudah bergerak, merge biasa dengan hook tetap berlaku.
4. Paket lebih besar: satu story utuh (atau seluruh sisa bagian satu task) per developer, selama tetap satu bidang dan satu reviewer sanggup membacanya.
5. Register dokumen (`docs/backlog.md`, `docs/decision-log.md`, `docs/traceability.md`, `docs/sources.md`) ditulis orkestrator saat merge dari laporan developer (nomor yang dipesan, status, path). Developer hanya mengubah dokumen rancangan/kontrak yang langsung terkait kodenya, dan melaporkan baris register yang perlu ditambahkan.

## 1c. Ruang disk adalah tugas orkestrator (KEPUTUSAN-1591)

Berlaku sejak 2026-12-09 `[USER]` (Telegram: membersihkan cache build adalah tugas Claude, bukan user). Disk penuh pernah membuat verify merah tanpa kesalahan kode (2026-11-28, 2026-12-08).

1. Orkestrator memeriksa `df -h /` dan `docker system df` di setiap laporan per jam dan sebelum menjalankan commit (verify).
2. Bila disk terpakai > 85% atau sisa < 30 GB, orkestrator sendiri membersihkan, tanpa meminta user:
   - `cargo clean --target-dir <worktree>/target` untuk worktree yang agent-nya sudah selesai atau sedang menunggu (bukan yang sedang build);
   - `docker builder prune -af` (build demo berikutnya lebih lama);
   - `docker volume prune -f` (hanya volume anonim; volume bernama demo tetap aman);
   - hapus worktree dan branch agent yang sudah di-merge (`git worktree remove`, `git branch -D`).
3. Yang tidak boleh dihapus: worktree yang ditandai jangan dihapus oleh user, `target/` milik agent yang sedang build, volume bernama, data demo, dan `secrets/`.
4. Bila suatu perintah pembersihan ditolak izin, jangan disiasati: baru minta user menjalankannya, dengan perintah lengkap yang bisa disalin (termasuk `cd` ke repo).
5. Agent developer memakai `target/` di worktree sendiri dan tidak membersihkan di luar worktree-nya; pembersihan lintas worktree hanya oleh orkestrator.
6. Hasil pembersihan (GB yang dibebaskan, sisa disk) dicantumkan di laporan per jam berikutnya.

## 2. Kriteria blokir fact-checker

Fact-checker dan reviewer hanya boleh memberi status **blokir** untuk:

1. Fakta bisnis tanpa `[USER]`/`[DOK]` yang sah, atau fakta bisnis yang berlabel `[ASUMSI]`/`[KEPUTUSAN]`.
2. Fakta eksternal (versi, API, regulasi, kemampuan teknis) yang salah, tanpa `[SRC]` dari sumber resmi, atau sumbernya tidak mendukung klaim.
3. Kontradiksi dengan dokumen yang sudah lulus gate, bila kontradiksi itu mengubah keputusan, perilaku, angka, peran, atau istilah.
4. Keputusan bisnis yang diambil penyusun tanpa dibawa ke user atau checkpoint.
5. Nomor `SRC`/`KEPUTUSAN`/`ASUMSI` yang dirujuk tetapi tidak terdaftar, atau klaim "teruji/terbukti" yang melebihi bukti eksekusi.

**Non-blokir** (dicatat singkat, paling banyak 5 butir terpenting, dan tidak memicu putaran ulang): rumusan kalimat, format, catatan perubahan, rentang penomoran, kolom "dipakai di", label yang kurang presisi tetapi tidak mengubah makna, dan rujukan silang kosmetik.

Cek ulang cukup memeriksa baris yang berubah untuk menutup blokir, tidak mengulang pemeriksaan penuh.

## 3. Riset secukupnya dan tepat waktu

- Riset hanya untuk pertanyaan yang sedang menentukan keputusan atau pekerjaan saat itu (*just-in-time*), bukan survei menyeluruh di muka.
- Cukup sumber primer resmi yang menjawab pertanyaan, lalu berhenti. Umumnya 1–3 halaman per pertanyaan; rujukan desain visual sekitar 5–8 halaman.
- Versi, API, dan kemampuan pustaka diverifikasi saat dipakai (misalnya saat menambah dependensi di Tahap 8), bukan semuanya di depan.
- Hasil dicatat ringkas di `docs/sources.md`. Laporan riset panjang hanya dibuat bila user memintanya.

## 4. Pemilihan model per kelas task

Default per tahap mengikuti tabel "Daftar tahap" di `SKILL.md`. Di dalam tahap, pilih per kelas task dan jangan berlebihan. Model dan effort ditulis di parameter `model`/`effort` pemanggilan subagent pelaksana (satu subagent seperti `perencana` dipakai banyak tahap dengan effort berbeda, jadi frontmatter-nya saja tidak cukup).

| Kelas task | Model | Effort |
| --- | --- | --- |
| Keputusan arsitektur, model data, modul T1, review keamanan/DBA, consistency review Tahap 8 | Opus | high |
| Perencanaan (PRD, phase plan), desain visual yang dinilai user (FE) | Opus | medium–high |
| Fitur T2, dokumen standar, design guideline, test plan, fact-check substantif | Sonnet | medium |
| Pekerjaan mekanis T3: format, rename, merapikan, meringkas, pemetaan | Sonnet (low) atau Haiku | low |

Reviewer independen memakai frontmatter masing-masing, kecuali tingkat task menuntut lain (misalnya fact-check dokumen T2 cukup Sonnet).

## 5. Commit dan push per tahap dan per task

- **Tahap selesai** (gate lolos, termasuk status `selesai (menunggu checkpoint N)`): commit, merge ke `main`, lalu push `main` tanpa menunggu checkpoint.
- **Pekerjaan tahap yang panjang**: commit dan push branch tahap per bagian yang selesai.
- **Tahap 8**: satu commit dan push per task, setelah `scripts/verify.sh` hijau dan code review lolos.
- Tetap hanya commit hijau. Tidak ada `--no-verify`, tidak mengubah hook.
- Push ke GitHub tanpa mengubah konfigurasi git global: `GIT_TERMINAL_PROMPT=0 git -c credential.helper= -c 'credential.helper=!gh auth git-credential' push`. `GIT_TERMINAL_PROMPT=0` mencegah perintah menggantung menunggu kata sandi. Repositori sebaiknya privat sebelum push pertama.
