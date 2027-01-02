# Skema Fisik PostgreSQL: Ruang Sehat

Tanggal: 2026-11-18
Versi: 1.2 draf (2026-12-09, CR-057 Paket 0: §8 baris `KP-YYMMDD-XXXXXX`, §16 rancangan fisik pembayaran invoice korporat dan penutupan manual pesanan, belum dimigrasi; menunggu review DBA dan gate). Sebelumnya 1.1 (2026-11-21, F1-T62, `[KEPUTUSAN-294]`: blind index NIK staf `app.account.staff_nik_bidx` + `staff_nik_bidx_key_version` di §4.3 dan §7.2; migrasi `20261123310000_identity_account_staff_nik_bidx.sql`). Versi 1.0, disetujui di gate Tahap 5, 2026-11-18 `[USER] T5-G4`
Penyusun: Claude (persona DBA senior + Principal Engineer)
Tingkat ketelitian: **T1 Kritis** (model data, migrasi, hak role, RLS, audit, enkripsi)
Target: PostgreSQL 18.7, dijalankan sendiri `[SRC-118]` `[KEPUTUSAN-77]`

Dokumen ini adalah **lapisan fisik yang melengkapi** `docs/04-data-dictionary.md` (selanjutnya "DD"), yang sudah dikunci di gate Tahap 4 `[USER] T4-G5`. Tipe kolom, CHECK isi, kelas tabel, dan hak role per kelas **tidak disalin ulang**; sumber kebenarannya tetap DD. Di sini hanya ada keputusan fisik yang di DD ditandai "ditetapkan Tahap 5" atau belum diatur. Kontradiksi dan celah atas DD tidak diperbaiki diam-diam, tetapi dicatat di §14.

---

## 0. Cara membaca

| Penanda | Arti |
| --- | --- |
| `[DOK: DD §x]` | `docs/04-data-dictionary.md` bagian x (dokumen lulus gate) |
| `[DOK: ADR-xxx]` | Keputusan arsitektur di `docs/adr/` |
| `[USER] T5-Qx` | Jawaban user Tahap 5 (`docs/05-catatan-stack.md`) |
| `[SRC-xx]` | Fakta eksternal terverifikasi di `docs/sources.md`. Dokumen ini tidak menambah SRC baru |
| `[KEPUTUSAN-xx]` | Nomor 74–89 sudah terdaftar. Dari dokumen ini (§15): 90–109 dan 139–142 (versi 0.1; 139–142 adalah nomor ulang oleh orkestrator), serta 153–159 (perbaikan putaran 1). Dicatat orkestrator di `docs/decision-log.md` |
| `CR-014` | Change request atas data dictionary yang dicatat orkestrator (tabel acuan retensi DEK, hak pembersihan `rme_worker`). Bagian bertanda "berlaku setelah CR-014" baru mengikat setelah CR-014 disetujui di gate Tahap 5 |
| **(V8)** | Perilaku atau sintaks PostgreSQL/pustaka yang **belum terdaftar sebagai SRC**. Wajib diverifikasi ke dokumentasi resmi versi terpasang dan dibuktikan test migrasi di Tahap 8 Fase 1 sebelum diandalkan. Bila verifikasi menunjukkan perilaku berbeda, rancangan terkait kembali ke DBA, tidak diakali di kode |
| `[TIDAK DIKETAHUI]` | Belum ada informasi; pemilik disebut di sampingnya |

Semua SQL di dokumen ini adalah **rancangan**, bukan migrasi siap pakai. Migrasi sungguhan ditulis di Tahap 8 dan wajib lolos `scripts/verify.sh` langkah 2 `[KEPUTUSAN-82]`.

Pemetaan butir instruksi ke bagian: (1) §1, (2) §2, (3) §4, (4) §3, (5) §5, (6) §6, (7) §7, (8) §8, (9)–(10) §9, (11) §10, (12) §11, (13) §15. Test katalog wajib dirangkum di §12, butir DD yang masih terbuka di §13.

---

## 1. Penamaan objek database

Dasar: snake_case untuk semua nama, termasuk index dan constraint `[DOK: ADR-001]`; nama constraint ditetapkan Tahap 5 `[DOK: DD §0.2]`.

### 1.1 Pola

| Objek | Pola | Contoh | Sumber |
| --- | --- | --- | --- |
| Primary key | `pk_<tabel>` | `pk_patient_order` | `[KEPUTUSAN-90]` |
| Foreign key | `fk_<tabel>_<kolom1>[_<kolom2>...]` (semua kolom lokal, urut sesuai definisi) | `fk_payment_capture_payment_receipt_id_patient_order_id` | `[KEPUTUSAN-90]` |
| Unique constraint penuh | `uq_<tabel>_<kolom...>` | `uq_order_status_event_patient_order_id_version` | `[KEPUTUSAN-90]` |
| Partial unique index | `uqp_<tabel>_<kolom...>` | `uqp_account_idp_realm_idp_subject` | `[KEPUTUSAN-90]` |
| Index biasa / partial | `ix_<tabel>_<kolom...>[_<kualifikasi>]` | `ix_job_run_at_queued`, `ix_partner_service_name_trgm` | `[KEPUTUSAN-90]` |
| CHECK | `ck_<tabel>_<kolom atau makna>` | `ck_account_status`, `ck_order_price_lock_total`, `ck_rs_admin_role_soft_delete` | `[KEPUTUSAN-90]` |
| Exclusion constraint (bila dipakai, §13) | `ex_<tabel>_<kolom...>` | `ex_consultation_slot_health_worker_id_range` | `[KEPUTUSAN-90]` |
| Trigger | `tg_<tabel>_<tujuan>` | `tg_journal_line_reject_ud`, `tg_journal_line_reject_truncate`, `tg_data_key_one_way` | `[KEPUTUSAN-90]` |
| Fungsi | `fn_<tujuan>` di skema `util` (pustaka bersama) atau skema bisnis (fungsi khusus) | `util.fn_reject_modification`, `audit.fn_chain_head` | `[KEPUTUSAN-90]` |
| Prosedur | `pr_<tujuan>` | `audit.pr_archive_detach` | `[KEPUTUSAN-157]` |
| Kebijakan RLS | `pol_<tabel>_<role atau tujuan>` | `pol_rme_visit_tenant`, `pol_rme_job_worker_queue` | `[KEPUTUSAN-90]` |
| Partisi bulanan | `<induk>_yYYYYmMM` | `audit_event_y2027m03` | Mengikuti contoh `measurement_y2006m02` di halaman partisi `[SRC-39]`; `[KEPUTUSAN-90]` |
| Database, skema, role | §2 dan §3 | | |

Aturan tambahan:
- Nama constraint dan index unik per skema, bukan hanya per tabel. Karena nama memuat nama tabel, bentrokan hanya terjadi bila dua constraint di satu tabel punya kolom sama; yang kedua diberi akhiran makna (misalnya `_wadah`).
- Sasaran FK selalu dideklarasikan sebagai `CONSTRAINT uq_... UNIQUE (...)`, bukan sebagai index unik, sesuai catatan DD A8.13 (persyaratan PostgreSQL atas sasaran FK **(V8)**).
- Tanpa `serial`/`identity`/sequence untuk kolom bisnis. PK UUIDv7 dibuat aplikasi `[DOK: ADR-002]`; `audit_event.seq` dihitung relay (§6.4) karena sequence dapat melompat saat rollback **(V8)**, padahal `seq` wajib tanpa celah `[DOK: DD B1]`.

### 1.2 Batas panjang

Batas panjang identifier PostgreSQL adalah 63 byte, dan nama yang lebih panjang dipotong tanpa galat **(V8)**. Supaya pemotongan tidak pernah terjadi diam-diam `[KEPUTUSAN-90]`:
- **Batas proyek 60 byte** untuk semua nama yang kita tulis.
- Bila nama lengkap melebihi 60 byte, bagian `<tabel>` diganti **alias tabel** (maksimal 20 karakter) yang dicatat di komentar tabel (§4.1), dan bila masih panjang bagian kolom diganti makna singkat. Contoh: `fk_ivr_status_event_identity_verification_request_id` (54 byte) untuk `identity_verification_request_status_event`.
- Test katalog (§12 T-01) gagal bila ada nama ≥ 61 byte di skema milik proyek. Nama yang tepat 63 byte adalah tanda pemotongan, sehingga ikut tertangkap.
- Objek turunan otomatis (index dan constraint di partisi audit) dikecualikan dari pola, karena namanya dibuat PostgreSQL.

---

## 2. Organisasi instans, database, skema, dan ekstensi

Tiga instans PostgreSQL production sesuai ADR-019 butir 3 dan topologi VPS `[DOK: ADR-019]` `[KEPUTUSAN-78]`: (a) `db-app`, (b) `db-audit`, (c) `db-rme`. Staging menjalankan tiga klaster terpisah di `stg-db` `[KEPUTUSAN-78]`; lokal dan test memakai testcontainers PostgreSQL 18 `[KEPUTUSAN-74]`. Nama database dan skema sama di semua lingkungan.

### 2.1 Database dan skema

| Instans | Database | Skema | Pemilik skema | Isi | Sumber |
| --- | --- | --- | --- | --- | --- |
| (a) `db-app` | `ruang_sehat` | `app` | `rs_migration` | Semua tabel DD bagian A | `[DOK: DD A]`, `[KEPUTUSAN-91]` |
| | | `util` | `rs_migration` | Fungsi bersama (trigger penolak, penjaga Log, satu arah `data_key`, kunci berlaku-mulai, penjaga migrasi) | `[KEPUTUSAN-91]` |
| | | `ext` | superuser bootstrap | Ekstensi `pg_trgm` | `[SRC-42]`, `[KEPUTUSAN-92]` |
| | `keycloak` | dikelola Keycloak | role `keycloak` | Data Keycloak 26.8.2; skemanya dibuat dan dimigrasi Keycloak sendiri (opsi skema Keycloak **(V8)**) | `[DOK: DD §0.10]`, `[SRC-121]` |
| (b) `db-audit` | `ruang_sehat_audit` | `audit`, `util` | `rs_audit_migration` | DD bagian B | `[DOK: DD B]`, `[DOK: ADR-009]` |
| | | `audit_detached` | `rs_audit_migration` | Partisi yang sudah di-*detach* dan menunggu penghapusan salinan daring (§6.5) | `[KEPUTUSAN-101]` |
| | `rme_audit` | `audit`, `util`, `audit_detached` | `rme_audit_migration` | DD bagian B + RLS tenant (§5.6) | `[DOK: DD §0.6 B]`, `[KEPUTUSAN-101]` |
| (c) `db-rme` | `rme` | `app`, `util`, `ext` | `rme_migration` | DD bagian C | `[DOK: DD C]` |

Aturan organisasi `[KEPUTUSAN-91]`:
1. **Satu skema bisnis per database** (`app` atau `audit`). Batas modul Ruang Sehat ditegakkan di kode dan test arsitektur, bukan skema per modul `[KEPUTUSAN-74]`. Skema per modul ditolak karena FK lintas modul banyak (misalnya `patient_order` dirujuk pembayaran, konsultasi, refund) dan `search_path` menjadi rumit.
2. **Skema `public` dihapus** di setiap database proyek saat bootstrap, sehingga tidak ada tempat objek liar. Test T-02 memastikan tidak ada objek di luar skema yang terdaftar.
3. **Database dimiliki superuser bootstrap**, bukan role migrasi. Role migrasi memiliki skema dan objek, tetapi tidak dapat `DROP DATABASE`.
4. **Hak `CONNECT` dan `TEMP` ke database dicabut dari `PUBLIC`** **(V8: hak bawaan PUBLIC atas database)**, lalu `CONNECT` diberikan per role grup. Akibatnya role `keycloak` tidak dapat masuk ke `ruang_sehat`, dan sebaliknya. Database `postgres` juga dicabut `CONNECT`-nya dari `PUBLIC`. Tanpa `TEMP`, role aplikasi tidak dapat membuat objek di `pg_temp` yang dapat membayangi nama di fungsi.
5. **`search_path`** dipasang di tingkat database (`ALTER DATABASE ... SET search_path`) dan per role login (`ALTER ROLE ... IN DATABASE ... SET search_path`) **(V8)**: `app, ext` untuk database aplikasi, `audit` untuk database audit. Pengaturan tingkat database juga berlaku bagi role migrasi dinamis yang tidak dapat diberi pengaturan per role di bootstrap (§3.4). Fungsi `SECURITY DEFINER` selalu memasang `SET search_path = pg_catalog, <skema>` sendiri dan merujuk tabel dengan nama berkualifikasi skema (praktik dokumentasi `CREATE FUNCTION` **(V8)**). Kode SQL di repository Rust memakai nama tabel tanpa skema dan bergantung pada `search_path` ini; pustaka bersama dan migrasi memakai nama berkualifikasi.
6. **Hak `EXECUTE` fungsi dicabut dari `PUBLIC`** lewat `ALTER DEFAULT PRIVILEGES FOR ROLE <pemilik> REVOKE EXECUTE ON FUNCTIONS FROM PUBLIC` dan `REVOKE` eksplisit per fungsi **(V8: bawaan EXECUTE untuk PUBLIC)**. Hak tabel **tidak** diberikan lewat default privileges, karena hak berbeda per kelas (§4).

### 2.2 Ekstensi

| Database | Ekstensi | Alasan | Sumber |
| --- | --- | --- | --- |
| `ruang_sehat` | `pg_trgm` di skema `ext` | Index trigram nama layanan, produk, rekanan, tenaga kesehatan | `[SRC-42]`, `[DOK: DD §0.2]` |
| `rme` | `pg_trgm` di skema `ext` | Pencarian tampilan terminologi dan nama | `[SRC-42]`, `[DOK: DD §0.2]` |
| `ruang_sehat_audit`, `rme_audit`, `keycloak` | — | | |

Ketentuan `[KEPUTUSAN-92]`:
- Ekstensi dibuat di **bootstrap** oleh superuser (§3.5), bukan oleh migrasi, karena role migrasi bukan superuser. Apakah `pg_trgm` dapat dibuat non-superuser **(V8)**; bila dapat, keputusan ini tetap berlaku demi pemisahan hak.
- Operator class trigram dirujuk berkualifikasi: `USING gin (name ext.gin_trgm_ops)` **(V8: sintaks opclass berkualifikasi skema)**.
- **Tidak memakai** `pgcrypto` (enkripsi di aplikasi, ADR-013 alternatif ditolak) dan tidak memakai fungsi `uuidv7()` sebagai nilai bawaan kolom (§4.2). PostgreSQL 18 menyediakan `uuidv7()` `[SRC-32]`, tetapi ID tetap dibuat aplikasi `[DOK: ADR-002]` `[KEPUTUSAN-74]`.
- `pg_stat_statements` untuk analisis performa: dievaluasi Tahap 8 (memerlukan pengaturan server **(V8)**; teks query hanya berisi placeholder parameter, sehingga tidak memuat nilai data, perilaku ini juga **(V8)**).
- Ekstensi `btree_gist` hanya bila pencegahan tumpang tindih slot memakai exclusion constraint (§13 butir b); belum diputuskan.

---

## 3. Role database dan kredensial

### 3.1 Prinsip

1. **Role grup `NOLOGIN` memegang hak; role login per proses menjadi anggotanya.** Hak per kelas diberikan ke role grup sesuai DD §0.6. Role login per proses memberi atribusi di log dan `pg_stat_activity`, batas koneksi, dan batas waktu per proses tanpa memecah hak `[KEPUTUSAN-97]`.
2. **Nama fisik berawalan sistem.** Role berlaku untuk seluruh klaster, bukan per database **(V8)**, sementara database audit Ruang Sehat dan audit RME berbagi instans (b) dengan role terpisah `[DOK: ADR-009 butir 4]`. Karena itu nama logis DD dipetakan ke nama fisik berawalan (§3.2). Awalan juga dipakai di (a) dan (c) supaya lingkungan lokal yang menjalankan semua database di satu klaster tetap tanpa bentrokan `[KEPUTUSAN-97]`.
3. **Atribut setiap role proyek**: `NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS`; role login ditambah `LOGIN INHERIT CONNECTION LIMIT <n>`; role grup `NOLOGIN`. Hanya superuser bootstrap yang melewati RLS, karena superuser dan role `BYPASSRLS` selalu melewati RLS `[SRC-34]`. Superuser production hanya lewat akses darurat `[DOK: ADR-021]` `[KEPUTUSAN-79]`.
4. **Role aplikasi bukan pemilik tabel**, karena pemilik tabel normalnya melewati RLS `[SRC-34]` `[DOK: ADR-012 butir 6]`.
5. Keanggotaan diberikan dengan pewarisan hak (`INHERIT`). Opsi per keanggotaan (`INHERIT`, `SET`, `ADMIN`) di PostgreSQL 16 ke atas **(V8)**.

### 3.2 Daftar role per instans

**(a) `db-app`, database `ruang_sehat` dan `keycloak`**

| Nama logis DD §0.6 | Role grup (NOLOGIN) | Role login (proses) | Kredensial | Sumber |
| --- | --- | --- | --- | --- |
| `rs_app` | `rs_app` | `rs_api` (api), `rs_realtime` (realtime), `rs_worker` (worker) | Password statis di OpenBao KV `[KEPUTUSAN-79]` | `[DOK: DD §0.6 A]`, `[KEPUTUSAN-74]` |
| `audit_relay` | `rs_audit_relay` | `rs_audit_relay_login` (audit-relay) | KV | `[DOK: ADR-009 butir 3]` |
| `privacy_worker` | `rs_privacy_worker` | `rs_privacy_worker_login` (deployment `rs-backend privacy-worker`, §3.3) | KV | `[DOK: ADR-013 §5]`, `[KEPUTUSAN-153]` |
| `key_rotation` | `rs_key_rotation` | Tanpa role login tetap; anggota dinamis dari OpenBao saat prosedur bungkus ulang (§3.4) | Dinamis | `[DOK: DD A19.7]`, `[KEPUTUSAN-96]` |
| `rs_migration` | `rs_migration` (pemilik skema `app`, `util`) | Tanpa role login tetap; anggota dinamis dari OpenBao saat migrasi | Dinamis `[SRC-224]` | `[DOK: ADR-021 butir 4]` |
| — | `rs_ops_monitor` (anggota role pemantauan bawaan `pg_monitor` **(V8)**) | `rs_metrics` (agen metrik); manusia lewat kredensial dinamis | KV / dinamis | `[KEPUTUSAN-80]` |
| — | — | `keycloak` (pemilik database `keycloak`) | KV | `[DOK: DD §0.10]` |

**(b) `db-audit`, database `ruang_sehat_audit` dan `rme_audit`**

| Nama logis DD §0.6 B | Ruang Sehat (grup / login) | RME (grup / login) | Proses pemegang |
| --- | --- | --- | --- |
| `audit_writer` | `rs_audit_writer` / `rs_audit_writer_login` | `rme_audit_writer` / `rme_audit_writer_login` | Deployment `audit-relay` sistem masing-masing |
| `audit_reader` | `rs_audit_reader` / `rs_audit_reader_login` | `rme_audit_reader` / **tanpa role login** | api backoffice (RS). Di RME role grup dibuat sesuai DD, tetapi role login baru dibuat bila ada proses pemegangnya; RME tidak memakainya untuk Admin Fasyankes `[DOK: DD §0.6 B]` |
| `audit_verifier` | `rs_audit_verifier` / `rs_audit_verifier_login` | `rme_audit_verifier` / `rme_audit_verifier_login` | Deployment `audit-verify` sistem masing-masing (verifikasi rantai harian dan ekspor arsip), **bukan** deployment relay `[KEPUTUSAN-141]` |
| `audit_tenant_reader` | — | `rme_audit_tenant_reader` / `rme_audit_tenant_reader_login` | rme api |
| `audit_migration` | `rs_audit_migration` (pemilik) | `rme_audit_migration` (pemilik) | Dinamis, pipeline migrasi dan prosedur arsip |

**(c) `db-rme`, database `rme`**

| Nama logis DD §0.6 C | Role grup | Role login | Sumber |
| --- | --- | --- | --- |
| `rme_app` | `rme_app` | `rme_api` | `[DOK: DD §0.6 C]` |
| `rme_auth` | `rme_auth` | `rme_api_auth` (pool kecil di proses api, dipakai sebelum konteks tenant dipasang) | `[KEPUTUSAN-55]` |
| `rme_worker` | `rme_worker` | `rme_worker_login` | `[KEPUTUSAN-55]` |
| `rme_operator` | `rme_operator` | `rme_api_operator` (jalur operator di proses api) | `[DOK: ADR-012 butir 6]` |
| `audit_relay` | `rme_audit_relay` | `rme_audit_relay_login` | `[DOK: ADR-009 butir 3]` |
| `privacy_worker` | `rme_privacy_worker` | `rme_privacy_worker_login` | `[DOK: ADR-013 §5]` |
| `key_rotation` | `rme_key_rotation` | dinamis | `[KEPUTUSAN-96]` |
| `rme_migration` | `rme_migration` (pemilik) | dinamis | `[DOK: ADR-021]` |
| — | `rme_ops_monitor` | `rme_metrics` | `[KEPUTUSAN-80]` |

Test T-05 (§12) memastikan: tidak ada role proyek dengan `BYPASSRLS` atau `SUPERUSER`; `CREATEROLE` hanya pada `openbao_*_admin`; role grup tidak dapat login; tidak ada role login yang menjadi anggota dua grup yang saling meniadakan (`*_privacy_worker` dan `*_key_rotation`, grup aplikasi dan grup migrasi, atau `*_audit_writer` dan `*_audit_verifier`).

### 3.3 Deployment, identitas, dan kredensial

Subcommand binary (keputusan orkestrator atas F-P09 dan F-P10): `rs-backend api|realtime|worker|audit-relay|audit-verify|privacy-worker` dan `rme-backend api|worker|audit-relay|audit-verify|privacy-worker`. Setiap subcommand adalah **deployment tersendiri dengan identitas OpenBao sendiri** dan policy minimum `[KEPUTUSAN-79]` `[KEPUTUSAN-141]` `[KEPUTUSAN-153]`.

| Deployment | Kredensial database yang dipegang | Hak lain | Catatan |
| --- | --- | --- | --- |
| `rs-backend api` | `rs_api` (ruang_sehat), `rs_audit_reader_login` (ruang_sehat_audit) | Transit `datakey`/`decrypt` | |
| `rs-backend realtime` | `rs_realtime` | sesuai kebutuhan baca chat | |
| `rs-backend worker` | `rs_worker` | Transit `datakey`/`decrypt` | Tidak memegang kredensial audit, privasi, atau rotasi (M-23) |
| `rs-backend audit-relay` | **hanya** `rs_audit_relay_login` + `rs_audit_writer_login` (termasuk `INSERT` `audit_chain_anchor`, DD §0.6 B) | Tulis-saja (tanpa hapus/timpa) ke bucket WORM jangkar kepala rantai, kredensial lewat OpenBao `[KEPUTUSAN-286]` | ADR-009 butir 3 dan 5 `[DOK: ADR-009]`; satu aktif lewat kunci 7001001; menulis jangkar kepala rantai (diagram arsitektur §4.3) `[KEPUTUSAN-286]` |
| `rs-backend audit-verify` | **hanya** `rs_audit_verifier_login` | Baca bucket WORM kepala rantai dan tulis berkas arsip ke bucket WORM; kirim peringatan langsung ke security log | Verifikasi rantai harian dan ekspor arsip (§6.5); satu aktif lewat kunci 7001003 |
| `rs-backend privacy-worker` | **hanya** `rs_privacy_worker_login` | Hapus objek di object storage (wadah yang dimusnahkan, ADR-018); **tanpa** Transit `decrypt`/`datakey` | Retensi, crypto-shredding, anonimisasi; penjadwalan internal; satu aktif lewat kunci 7001004 |
| `rme-backend api` | `rme_api`, `rme_api_auth`, `rme_api_operator` (rme), `rme_audit_tenant_reader_login` (rme_audit) | Transit RME | |
| `rme-backend worker` | `rme_worker_login` | Transit RME; hapus objek `rme_upload_slot` kedaluwarsa (§5.7) | |
| `rme-backend audit-relay` | **hanya** `rme_audit_relay_login` + `rme_audit_writer_login` (termasuk `INSERT` `audit_chain_anchor`, DD §0.6 B) | Seperti `rs-backend audit-relay`: tulis-saja ke bucket WORM jangkar lewat OpenBao `[KEPUTUSAN-286]` | Kunci 7002001 `[KEPUTUSAN-286]` |
| `rme-backend audit-verify` | **hanya** `rme_audit_verifier_login` | Seperti `rs-backend audit-verify` | Kunci 7002003 |
| `rme-backend privacy-worker` | **hanya** `rme_privacy_worker_login` | Seperti `rs-backend privacy-worker` | Kunci 7002004 |

Alasan pemisahan verifikasi dari relay (DBA5-B01): role verifier dapat membaca seluruh audit dan menulis hasil verifikasi. Bila keduanya di deployment relay, relay yang dibobol dapat menulis rantai palsu sekaligus mencatat hasil `match`, sehingga deteksi manipulasi ADR-009 butir 5 diperiksa oleh pihak yang diperiksa. `audit-verify` mencocokkan rantai dengan kepala rantai yang **dibaca langsung dari bucket WORM**, tidak hanya dari tabel `audit_chain_anchor`, dan mengirim peringatan ketidakcocokan ke security log secara mandiri `[DOK: ADR-009 butir 3, 5]` `[KEPUTUSAN-141]`.

Masukan pekerja privasi untuk permintaan penghapusan (US-1605) kelak memerlukan kanal masukan lewat CR (misalnya tabel O `privacy_task`); di luar cakupan dokumen ini.

### 3.4 Kredensial dinamis OpenBao untuk pemilik skema

OpenBao database secrets engine membangkitkan kredensial PostgreSQL berumur pendek (`default_ttl`/`max_ttl`, `VALID UNTIL`) `[SRC-224]`, dipakai untuk pemilik skema saat migrasi dan akses administratif `[KEPUTUSAN-79]`.

Masalah yang harus dicegah: objek yang dibuat oleh role login dinamis akan **dimiliki role dinamis itu**, sehingga role tidak dapat dihapus saat kedaluwarsa dan kepemilikan tersebar. Karena itu `[KEPUTUSAN-97]`:

```sql
-- creation_statements role OpenBao "rs-migration" (sintaks templat dari SRC-224;
-- klausa IN ROLE dan ALTER ROLE ... SET role adalah (V8))
CREATE ROLE "{{name}}" WITH LOGIN PASSWORD '{{password}}' VALID UNTIL '{{expiration}}'
  NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS
  IN ROLE rs_migration;
ALTER ROLE "{{name}}" SET role = 'rs_migration';   -- sesi langsung berjalan sebagai rs_migration
ALTER ROLE "{{name}}" SET search_path = app;        -- database audit: search_path = audit

-- revocation_statements
DROP ROLE IF EXISTS "{{name}}";
```
`search_path` dipasang di role dinamis (dan juga di tingkat database, §2.1 butir 5), karena skema `public` sudah dihapus: tanpa itu sqlx tidak menemukan tempat membuat tabel catatan migrasinya. Tabel catatan migrasi sqlx dengan demikian berada di skema `app` atau `audit` dan dimiliki role pemilik (T-02, T-04) **(V8: perilaku sqlx-cli 0.9.1)** (review N01).

`revocation_statements` hanya `DROP ROLE`. `REASSIGN OWNED`/`DROP OWNED` tidak dipakai, karena kemungkinan gagal dengan hak `ADMIN` saja **(V8)**, dan karena role dinamis seharusnya tidak memiliki objek apa pun: bila `DROP ROLE` gagal, itu tanda ada objek yang salah pemilik, dan T-04 menangkapnya (review N02).

| Role OpenBao | Grup sasaran | `default_ttl` / `max_ttl` (nilai awal) | Pemakai |
| --- | --- | --- | --- |
| `rs-migration`, `rme-migration`, `rs-audit-migration`, `rme-audit-migration` | Pemilik skema | 30 menit / 2 jam | Runner staging (token OIDC GitHub dibatasi `sub` repo + ref `main`) dan skrip deploy production lewat bastion `[KEPUTUSAN-81]` `[USER] T5-Q8` |
| `rs-key-rotation`, `rme-key-rotation` | `*_key_rotation` | 1 jam / 4 jam | Prosedur bungkus ulang DEK (§7.3), dua orang |
| `rs-ops-monitor`, `rme-ops-monitor` | `*_ops_monitor` | 1 jam / 8 jam | Diagnosis manusia (MFA OpenBao) |
| Akses darurat (superuser) | — | ditetapkan sebelum go-live | `[KEPUTUSAN-79]`, PT-38 |

Pengaman berlapis:
- **Penjaga di setiap berkas migrasi** memeriksa `current_user` = role pemilik (§11.2). Bila `ALTER ROLE ... SET role` ternyata tidak berlaku, migrasi gagal di baris pertama, tidak membuat objek dengan pemilik salah.
- Test T-04: semua objek di skema proyek, termasuk tabel catatan migrasi sqlx, dimiliki role pemilik **(V8: nama dan lokasi tabel catatan migrasi sqlx-cli 0.9.1)**.
- Koneksi OpenBao ke PostgreSQL memakai role `openbao_rs_admin` (instans a), `openbao_rme_admin` (instans c), dan **satu koneksi per database audit** di instans (b): `openbao_rs_audit_admin` dan `openbao_rme_audit_admin`. Atributnya LOGIN, `CREATEROLE`, opsi `ADMIN` hanya atas grup sasaran di tabel di atas, tanpa superuser. Kemampuan role `CREATEROLE` non-superuser untuk memberi keanggotaan di PostgreSQL 16 ke atas **(V8)**. Role ini setara kuatnya dengan pemilik skema, sehingga: passwordnya hanya di OpenBao; perubahannya tercatat di log audit OpenBao `[SRC-226]`; baris `pg_hba` untuk role ini hanya mengizinkan alamat host OpenBao (`bao-1`, `bao-2`, `bao-3`) `[KEPUTUSAN-78]` (review N02).
- **Pencegahan password masuk log** (review N08): `ALTER ROLE openbao_*_admin SET log_min_error_statement = 'panic'` dan `SET log_statement = 'none'`, supaya statement `CREATE ROLE ... PASSWORD` yang gagal tidak tercatat beserta teksnya **(V8: parameter ini mungkin hanya dapat dipasang superuser; dipasang di bootstrap)**. Agen metrik tidak mengekspor teks query dari `pg_stat_activity`.
- Password role login aplikasi disimpan di OpenBao KV `[KEPUTUSAN-79]`. Rotasi: admin bootstrap menjalankan `ALTER ROLE ... PASSWORD` dengan **verifier SCRAM yang sudah di-hash di sisi klien**, sehingga password terbuka tidak pernah dikirim ke server atau tercatat **(V8)**; lalu KV diperbarui dan proses di-restart bergulir. Prosedur tertulis sebelum go-live `[KEPUTUSAN-88]`. Fitur rotasi otomatis role statis di OpenBao dievaluasi Tahap 8 **(V8)**.

### 3.5 Bootstrap klaster (`db/roles/`)

Keputusan orkestrator atas F-P08: `db/roles/` adalah **bootstrap klaster yang dijalankan superuser**, bukan pemilik skema seperti tertulis di KEPUTUSAN-89 `[KEPUTUSAN-97]`. Pembuatan role berlaku untuk seluruh klaster dan memerlukan hak yang tidak dimiliki pemilik skema. Pelaksana: production dan staging lewat akses darurat (PT-38) `[KEPUTUSAN-79]`; `verify.sh` lewat superuser testcontainer, sebelum migrasi dijalankan. Skrip **idempoten** dan **tanpa password** (password diisi terpisah, §3.4). Isinya, berurutan:
1. `CREATE ROLE` grup dan login (§3.2), termasuk `openbao_*_admin`, dengan atribut §3.1; keanggotaan `GRANT <grup> TO <login>` dengan opsi keanggotaan yang ditulis eksplisit **(V8)**.
2. `CREATE DATABASE` (pemilik superuser bootstrap), `REVOKE CONNECT, TEMP ON DATABASE ... FROM PUBLIC`, `GRANT CONNECT` per grup; `REVOKE CONNECT ON DATABASE postgres FROM PUBLIC`.
3. Per database: `DROP SCHEMA public`, `CREATE SCHEMA app|audit|util AUTHORIZATION <pemilik>`, `CREATE SCHEMA ext` + `CREATE EXTENSION pg_trgm SCHEMA ext`, `GRANT USAGE ON SCHEMA` ke grup yang berhak, dan `ALTER DEFAULT PRIVILEGES FOR ROLE <pemilik> REVOKE EXECUTE ON FUNCTIONS FROM PUBLIC`.
4. `ALTER DATABASE <db> SET search_path` dan `TimeZone = 'UTC'` (§2.1, §10.1); `ALTER ROLE <login> IN DATABASE <db> SET` untuk `search_path` dan batas waktu (§10.2); pengaturan log `openbao_*_admin` (§3.4).

**Hak per tabel tidak ada di `db/roles/`**, tetapi di berkas migrasi yang sama dengan `CREATE TABLE`-nya (§4), supaya tabel baru tidak pernah ada tanpa hak yang benar atau dengan hak berlebih. T-03 dan T-05 juga dijalankan berkala terhadap staging dan production (dengan role pemantauan), untuk menangkap penyimpangan hak yang dibuat di luar skrip. Teks KEPUTUSAN-89 dan `docs/coding-standards.md` §5.3 perlu diselaraskan oleh orkestrator (§14 F-P08).

---

## 4. Templat DDL per kelas tabel

### 4.1 Ketentuan umum

1. **Komentar tabel sebagai penanda kelas** `[KEPUTUSAN-94]`. Setiap tabel diberi `COMMENT ON TABLE ... IS 'class:<M|MS|MK|T|R|P|O|L|OH|A> module:<modul> [alias:<alias>] [log_category:<kategori>]'` (`MS` = Master snapshot, `MK` = Master khusus kunci data, `OH` = Operasional hak khusus seperti outbox audit, `A` = tabel database audit, yang haknya mengikuti DD §0.6 B, bukan aturan kelas L aplikasi). Kolom bertanda "Anonimkan" di DD diberi `COMMENT ON COLUMN ... IS 'anonymize'`. Test katalog (§12 T-06–T-09) membaca penanda ini dan membandingkan hak, trigger, dan hak per kolom `privacy_worker` dengan aturan DD §0.6. Dengan begitu kesesuaian kelas dan hak diperiksa mesin, bukan hanya checklist DBA `[DOK: ADR-008 konsekuensi]`.
2. **Nilai bawaan kolom** `[KEPUTUSAN-93]`:
   - `id uuid NOT NULL` **tanpa** nilai bawaan. UUIDv7 dibuat aplikasi dengan `Uuid::now_v7` `[SRC-238]` `[DOK: ADR-002]`. Baris tanpa ID gagal di `NOT NULL`, sehingga bug terlihat.
   - `created_at timestamptz NOT NULL DEFAULT now()`; aplikasi tidak mengirim nilainya. `now()` adalah waktu awal transaksi **(V8)**, yang memenuhi "jam server" STD-R `[DOK: DD §0.4]`.
   - `updated_at` diisi pernyataan `UPDATE` (`updated_at = now()`) bersama `updated_by`; tanpa trigger penyentuh.
   - Baris data acuan yang diisi migrasi (misalnya `order_status_transition`, `journal_account`) memakai literal UUIDv7 tetap di berkas migrasi, sehingga ID sama di semua lingkungan `[DOK: ADR-002]`.
3. **FK tanpa `CASCADE`**. Semua FK memakai perilaku bawaan `NO ACTION`, karena data tidak dihapus keras kecuali baris Operasional dan Log yang dihapus secara eksplisit `[DOK: ADR-003]` `[DOK: ADR-004]` `[KEPUTUSAN-93]`.
4. **Index FK** hanya sesuai daftar index di DD dan usulan §9.3. FK aktor (`created_by`, `updated_by`, `deleted_by`) tidak diindeks, karena akun tidak pernah dihapus keras. PostgreSQL tidak membuat index FK otomatis **(V8)**.
5. **Kolom terenkripsi** `<nama>_enc bytea` mendapat CHECK format (§7.1): `ck_<tabel>_<kolom>_format CHECK (<kolom> IS NULL OR (octet_length(<kolom>) >= 29 AND get_byte(<kolom>, 0) = 1))` **(V8: fungsi `get_byte`)** `[KEPUTUSAN-104]`. CHECK ini hanya memeriksa bentuk amplop, bukan isi, sehingga tidak bertentangan dengan DD §0.2 ("isi terenkripsi tidak dapat di-CHECK"). Tujuannya menangkap bug yang menulis teks terbuka.
6. `TRUNCATE` tidak diberikan ke role mana pun selain pemilik skema `[DOK: DD §0.6]`.
7. Hak diberikan ke **role grup** (§3.2), tidak pernah ke role login.

### 4.2 Fungsi bersama (skema `util`, dibuat sekali per database)

Fungsi ini adalah "pustaka migrasi" DD §D.3 `[DOK: DD §D]`. Semuanya `SECURITY INVOKER` (berjalan dengan hak pelaku, sehingga tidak menambah hak), memasang `search_path` tetap, dan merujuk tabel dengan nama berkualifikasi `[KEPUTUSAN-95]`. Galat trigger membatalkan statement pemicunya `[SRC-40]`. Pesan galat diawali kode tetap (`immutable_violation`, `retention_not_set`, `retention_not_expired`, `data_key_shredded`, `effective_row_locked`) supaya aturan peringatan di security log dapat mencocokkannya (ADR-009 butir 4) `[DOK: ADR-009]`.

```sql
-- (1) Penolak umum: dipakai trigger tingkat statement di kelas T, R, L, data_key, dan audit
CREATE FUNCTION util.fn_reject_modification()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog
AS $$
BEGIN
  RAISE EXCEPTION 'immutable_violation: % on %.% rejected', TG_OP, TG_TABLE_SCHEMA, TG_TABLE_NAME
    USING ERRCODE = 'insufficient_privilege';   -- nama kondisi galat (V8)
END;
$$;
REVOKE ALL ON FUNCTION util.fn_reject_modification() FROM PUBLIC;
```

```sql
-- (2) Penjaga DELETE kelas Log (database ruang_sehat). Argumen trigger:
--     TG_ARGV[0] = kategori retensi, TG_ARGV[1] = kolom acuan waktu (umumnya created_at),
--     TG_ARGV[2] = daftar end_action yang mengizinkan penghapusan baris, ditetapkan bersama PT-24,
--     TG_ARGV[3] = nama role grup pekerja privasi database ini ('rs_privacy_worker' / 'rme_privacy_worker')
CREATE FUNCTION util.fn_guard_log_delete()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog
AS $$
DECLARE
  v_months     integer;
  v_end_action text;
  v_anchor     timestamptz;
BEGIN
  IF TG_NARGS < 4 OR NOT pg_has_role(TG_ARGV[3], 'MEMBER') THEN     -- (V8) semantik pg_has_role
    RAISE EXCEPTION 'immutable_violation: DELETE on %.% rejected', TG_TABLE_SCHEMA, TG_TABLE_NAME
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  SELECT rp.retention_months, rp.end_action INTO v_months, v_end_action
    FROM app.retention_policy rp
   WHERE rp.data_category = TG_ARGV[0]
     AND rp.deleted_at IS NULL
     AND rp.effective_from <= now()
   ORDER BY rp.effective_from DESC
   LIMIT 1;
  IF v_months IS NULL THEN                                            -- PT-24 belum terjawab: tidak ada yang terhapus
    RAISE EXCEPTION 'retention_not_set: % (%.%)', TG_ARGV[0], TG_TABLE_SCHEMA, TG_TABLE_NAME
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  IF TG_NARGS < 3 OR NOT (v_end_action = ANY (TG_ARGV[2]::text[])) THEN   -- end_action yang disepakati saja (review N05)
    RAISE EXCEPTION 'retention_action_not_allowed: % % (%.%)', TG_ARGV[0], v_end_action, TG_TABLE_SCHEMA, TG_TABLE_NAME
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  v_anchor := (to_jsonb(OLD) ->> TG_ARGV[1])::timestamptz;
  IF v_anchor IS NULL OR v_anchor > now() - make_interval(months => v_months) THEN
    RAISE EXCEPTION 'retention_not_expired: %.% id=%', TG_TABLE_SCHEMA, TG_TABLE_NAME, OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN OLD;
END;
$$;
```
Versi database `rme` identik kecuali membaca `app.rme_retention_policy`; nama role `rme_privacy_worker` datang dari argumen trigger `[DOK: DD §0.6 C]` (review DBA B10). Nama role di fungsi `util` selalu diteruskan lewat argumen trigger, tidak ditulis di badan fungsi, dan T-24 (§12) memastikan argumen dan badan fungsi di database `rme` hanya merujuk role `rme_*` (serta `rs_*` di `ruang_sehat`) (review putaran 2 catatan 4). Nilai berlaku diambil dengan pola berlaku-mulai DD §0.8. Kategori per tabel Log baru final bersama PT-24; selama kategori tidak punya baris kebijakan, semua `DELETE` ditolak `[DOK: DD §0.6]` `[DOK: ADR-013 §5]`.

Catatan untuk PT-24 (review N05):
- Nilai `end_action` di DD A6.6/C6.9 (`end_processing`, `anonymize`, `crypto_shred`) tidak memuat tindakan "hapus baris". Nilai yang mengizinkan penghapusan baris Log ditetapkan bersama PT-24; bila perlu nilai baru, itu perubahan CHECK DD lewat CR (§14 F-P14). Sampai itu, argumen ketiga trigger kosong dan semua `DELETE` ditolak.
- Beberapa tabel L dirujuk FK dari tabel non-L (misalnya `payment_receipt` → `payment_gateway_notification`; riwayat dan proyeksi SATUSEHAT → `satusehat_submission`), dan pasangan L→L memerlukan urutan hapus anak dulu `[DOK: DD A12.5, C5]`. Baris yang masih dirujuk tidak dapat dihapus (FK `NO ACTION`). Job retensi mencatat pelanggaran FK sebagai "dilewati" di `retention_run`, tidak sebagai galat yang menghentikan job. Kategori retensi tabel semacam ini ditetapkan bersama PT-24, atau FK-nya dibawa ke CR. Test T-22 (§12) menjaga daftar tabel L yang punya FK masuk dari non-L.

```sql
-- (3) Kunci baris berlaku-mulai (DD §0.8): baris yang sudah berlaku tidak boleh diubah atau di-soft delete
CREATE FUNCTION util.fn_effective_row_lock()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog
AS $$
BEGIN
  IF OLD.effective_from <= now() OR NEW.effective_from <= now() THEN
    RAISE EXCEPTION 'effective_row_locked: %.% id=%', TG_TABLE_SCHEMA, TG_TABLE_NAME, OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN NEW;
END;
$$;
```
Dipasang `BEFORE UPDATE ... FOR EACH ROW` di `margin_rule`, `partner_service_price`, `tax_rate` (EN-24), `default_margin` (KEPUTUSAN-1310), `partner_fee_rule`, `consultation_rate`, `business_parameter`, `payment_method_fee`, `retention_policy`, `consent_text_version`, dan `rme_retention_policy` `[DOK: DD §0.8, A3.1, C6.9]`.

```sql
-- (3b) Larangan menanggalmundurkan baris berlaku-mulai baru (review N07)
CREATE FUNCTION util.fn_effective_row_no_backdate()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog
AS $$
BEGIN
  IF NEW.effective_from < now() AND NOT pg_has_role(TG_ARGV[0], 'MEMBER') THEN   -- TG_ARGV[0] = role pemilik skema
    RAISE EXCEPTION 'effective_row_backdated: %.% effective_from=%', TG_TABLE_SCHEMA, TG_TABLE_NAME, NEW.effective_from
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN NEW;
END;
$$;
```
Dipasang `BEFORE INSERT ... FOR EACH ROW` di semua tabel pola §0.8 yang sama `[KEPUTUSAN-159]`. Tanpa ini, baris baru dengan `effective_from` di masa lalu dapat mengubah nilai yang "berlaku" untuk instan yang sudah lewat, padahal harga terkunci dan laporan merujuk instan itu (AB-17) `[DOK: DD §0.8]`.
- Perubahan yang berlaku segera ditulis aplikasi dengan `effective_from` dari jam server database di dalam SQL, bukan nilai dari jam aplikasi, sehingga tidak perlu toleransi. Penulis yang memakai `clock_timestamp()` (bukan `now()` = awal transaksi) mendapat waktu sesudah kunci diperoleh; `tax_rate` (US-812 AC4) menyerialkan penulis dengan `LOCK TABLE app.tax_rate IN SHARE ROW EXCLUSIVE MODE` lalu memakai `clock_timestamp()` untuk waktu segera dan untuk memeriksa waktu mendatang, serta menolak waktu berlaku yang sama dengan `409` (review DBA EN-24 F-2, F-3, N-4). `tax_rate` juga memasang `app.fn_tax_rate_cancel_only()` (`BEFORE UPDATE`): baris mendatang hanya dapat dibatalkan satu arah dengan aktor dan alasan (K-2).
- Pengecualian hanya untuk pemilik skema, yang namanya diteruskan sebagai argumen trigger (`'rs_migration'` atau `'rme_migration'`), yang mengisi nilai acuan awal lewat migrasi dengan tanggal literal (berkas migrasi direview). Saat migrasi, `current_user` = pemilik, sehingga `pg_has_role` bernilai benar **(V8)**.

```sql
-- (3c) Kunci versi teks persetujuan yang sudah terbit (DBA5-B03, DD A3.1)
CREATE FUNCTION app.fn_consent_text_version_published_lock()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog
AS $$
BEGIN
  IF OLD.published_at IS NOT NULL THEN
    IF NEW.consent_type    IS DISTINCT FROM OLD.consent_type
       OR NEW.version_label  IS DISTINCT FROM OLD.version_label
       OR NEW.content        IS DISTINCT FROM OLD.content
       OR NEW.effective_from IS DISTINCT FROM OLD.effective_from
       OR NEW.published_at   IS DISTINCT FROM OLD.published_at THEN
      RAISE EXCEPTION 'published_row_locked: consent_text_version id=%', OLD.id
        USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF OLD.change_notice_sent_at IS NOT NULL
       AND NEW.change_notice_sent_at IS DISTINCT FROM OLD.change_notice_sent_at THEN   -- hanya boleh diisi sekali
      RAISE EXCEPTION 'published_row_locked: change_notice_sent_at id=%', OLD.id
        USING ERRCODE = 'insufficient_privilege';
    END IF;
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_consent_text_version_published_lock() FROM PUBLIC;

CREATE TRIGGER tg_consent_text_version_published_lock
  BEFORE UPDATE ON app.consent_text_version
  FOR EACH ROW EXECUTE FUNCTION app.fn_consent_text_version_published_lock();
```
DD A3.1 menyatakan kolom isi tidak dapat diubah setelah `published_at` terisi `[DOK: DD A3.1]`. Tanpa trigger ini, teks yang sudah terbit dan sudah diberitahukan (US-104 AC4) masih dapat diubah sampai tanggal berlaku, dan `published_at` dapat dikosongkan, sehingga bukti persetujuan kehilangan integritasnya `[KEPUTUSAN-154]`. Aturan `fn_effective_row_lock` tetap berlaku di samping trigger ini. Pembatalan versi terbit yang belum berlaku dengan soft delete tetap mungkin sesuai DD §0.8 butir 2, dan tercatat E-16.

```sql
-- (3d) Kunci butir persetujuan milik versi terbit (DD A3.2; review putaran 2 catatan 3)
CREATE FUNCTION app.fn_consent_item_published_lock()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog
AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM app.consent_text_version v
              WHERE v.id IN (NEW.consent_text_version_id,
                             CASE WHEN TG_OP = 'UPDATE' THEN OLD.consent_text_version_id END)
                AND v.published_at IS NOT NULL) THEN
    RAISE EXCEPTION 'published_row_locked: consent_item (version published) id=%', NEW.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION app.fn_consent_item_published_lock() FROM PUBLIC;

CREATE TRIGGER tg_consent_item_published_lock
  BEFORE INSERT OR UPDATE ON app.consent_item
  FOR EACH ROW EXECUTE FUNCTION app.fn_consent_item_published_lock();
```
Butir persetujuan milik versi yang sudah terbit tidak dapat ditambah, diubah, atau di-soft delete, karena soft delete juga berupa `UPDATE` `[DOK: DD A3.2]` `[KEPUTUSAN-154]`. Pemeriksaan memakai versi induk lama dan baru, sehingga butir juga tidak dapat dipindah keluar dari versi terbit. Akibatnya butir harus lengkap sebelum `published_at` diisi; perubahan butir setelah terbit dilakukan dengan menerbitkan versi teks baru. Hak `DELETE` tidak diberikan untuk kelas Master `[DOK: DD §0.3]`.

Fungsi satu arah `data_key` di §4.10; penjaga migrasi di §11.2; konteks tenant RME di §5.2.

### 4.3 Kelas M (Master)

Contoh: `rs_admin_role` `[DOK: DD A1.2]`.

```sql
CREATE TABLE app.rs_admin_role (
  id            uuid        NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  created_by    uuid        NULL,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  updated_by    uuid        NULL,
  deleted_at    timestamptz NULL,
  deleted_by    uuid        NULL,
  delete_reason text        NULL,
  account_id    uuid        NOT NULL,
  sub_role      text        NOT NULL,
  CONSTRAINT pk_rs_admin_role PRIMARY KEY (id),
  CONSTRAINT fk_rs_admin_role_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_rs_admin_role_updated_by FOREIGN KEY (updated_by) REFERENCES app.account (id),
  CONSTRAINT fk_rs_admin_role_deleted_by FOREIGN KEY (deleted_by) REFERENCES app.account (id),
  CONSTRAINT fk_rs_admin_role_account_id FOREIGN KEY (account_id) REFERENCES app.account (id),
  CONSTRAINT ck_rs_admin_role_soft_delete CHECK (
    (deleted_at IS NULL AND deleted_by IS NULL AND delete_reason IS NULL)
    OR (deleted_at IS NOT NULL AND delete_reason IS NOT NULL)),
  CONSTRAINT ck_rs_admin_role_sub_role CHECK (sub_role IN
    ('super_admin','verifier','customer_service','finance','content','auditor','privacy_officer'))
);
CREATE UNIQUE INDEX uqp_rs_admin_role_account_id_sub_role
  ON app.rs_admin_role (account_id, sub_role) WHERE deleted_at IS NULL;   -- [SRC-33]
CREATE INDEX ix_rs_admin_role_sub_role ON app.rs_admin_role (sub_role) WHERE deleted_at IS NULL;
COMMENT ON TABLE app.rs_admin_role IS 'class:M module:identitas';

REVOKE ALL ON app.rs_admin_role FROM PUBLIC;
GRANT SELECT, INSERT, UPDATE ON app.rs_admin_role TO rs_app;        -- tanpa DELETE [DOK: ADR-003]
GRANT SELECT ON app.rs_admin_role TO rs_privacy_worker;
-- tabel ini tanpa kolom "Anonimkan", sehingga privacy_worker tidak mendapat UPDATE per kolom
```

`rs_admin_app_access` (CR-063, KEPUTUSAN-1850, migrasi `20261219700000_rs_admin_app_access.sql`) memakai pola yang sama untuk aplikasi Back Office yang boleh diakses setiap admin: kolom `app` (CHECK `patient_app`, `practitioner_app`, `corporate_web`, `partner_portal`, `public_site`, `general`), `uqp_rs_admin_app_access_account_id_app` (aktif saja), komentar `class:M module:identitas`, hak sama dengan `rs_admin_role`. Akses endpoint backoffice = sub-peran kebijakan rute **dan** aplikasi rute (ADR-012 amandemen CR-063). Pengisian awal migrasi memberi keenam aplikasi kepada setiap admin yang belum dihapus.

Tabel Master yang punya kolom "Anonimkan" (misalnya `care_recipient`) menambah hak per kolom `[SRC-35]` `[DOK: DD §0.2]`:
```sql
GRANT UPDATE (full_name, birth_date, sex, nik_bidx, nik_last4, anonymized_at, updated_at, updated_by)
  ON app.care_recipient TO rs_privacy_worker;
```
`account_owner_nik_registry` menambah `deleted_at`, `deleted_by`, `delete_reason` `[DOK: DD §0.6 A]`. `account` menambah `staff_nik_bidx` (kolom "Anonimkan" NIK staf, `[KEPUTUSAN-294]`) di samping `email`, `full_name`, `anonymized_at`, `updated_at`, `updated_by`; `staff_nik_bidx_key_version` tidak perlu diubah pekerja privasi `[DOK: DD A1.1]`. Pengecualian kelas Master: `order_status_transition` hanya `SELECT` untuk `rs_app` `[DOK: DD A8.13]`.

### 4.4 Kelas MS (Master snapshot)

Contoh: `order_personal_snapshot` `[DOK: DD A8.4]` `[KEPUTUSAN-69]`. Struktur kolom STD-M seperti §4.3; perbedaannya hanya hak:
```sql
COMMENT ON TABLE app.order_personal_snapshot IS 'class:MS module:pemesanan';
GRANT SELECT, INSERT ON app.order_personal_snapshot TO rs_app;               -- tanpa UPDATE
GRANT SELECT ON app.order_personal_snapshot TO rs_privacy_worker;
GRANT UPDATE (recipient_full_name, recipient_birth_date, recipient_sex, recipient_phone, address_line,
              province_code, city_code, district_code, postal_code, latitude, longitude, address_notes,
              anonymized_at, updated_at, updated_by)
  ON app.order_personal_snapshot TO rs_privacy_worker;
```

### 4.5 Kelas T (Transaksi)

Contoh: `order_partner_acknowledgement` `[DOK: DD A8.10]`.

```sql
CREATE TABLE app.order_partner_acknowledgement (
  id                uuid        NOT NULL,
  created_at        timestamptz NOT NULL DEFAULT now(),
  created_by        uuid        NULL,
  patient_order_id  uuid        NOT NULL,
  partner_order_ref text        NULL,
  CONSTRAINT pk_order_partner_acknowledgement PRIMARY KEY (id),
  CONSTRAINT fk_order_partner_acknowledgement_created_by FOREIGN KEY (created_by) REFERENCES app.account (id),
  CONSTRAINT fk_order_partner_acknowledgement_patient_order_id
    FOREIGN KEY (patient_order_id) REFERENCES app.patient_order (id),
  CONSTRAINT uq_order_partner_acknowledgement_patient_order_id UNIQUE (patient_order_id)
);
COMMENT ON TABLE app.order_partner_acknowledgement IS 'class:T module:pemesanan';

REVOKE ALL ON app.order_partner_acknowledgement FROM PUBLIC;
GRANT SELECT, INSERT ON app.order_partner_acknowledgement TO rs_app;
GRANT SELECT (id, created_at, patient_order_id) ON app.order_partner_acknowledgement TO rs_privacy_worker;

CREATE TRIGGER tg_order_partner_acknowledgement_reject_ud
  BEFORE UPDATE OR DELETE ON app.order_partner_acknowledgement
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_order_partner_acknowledgement_reject_truncate
  BEFORE TRUNCATE ON app.order_partner_acknowledgement
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();   -- TRUNCATE hanya tingkat statement [SRC-40]
```

Keputusan bentuk trigger `[KEPUTUSAN-95]`: trigger penolak `UPDATE`/`DELETE` di kelas T dan R memakai **tingkat statement**, sehingga statement ditolak walaupun tidak ada baris yang cocok (percobaan tetap terlihat di log). Dua trigger terpisah dipakai untuk `UPDATE OR DELETE` dan `TRUNCATE`. Akibat yang disengaja: `INSERT ... ON CONFLICT DO UPDATE` tidak dapat dipakai di tabel T, R, dan L (lagi pula role aplikasi tidak punya `UPDATE`); idempotensi memakai `ON CONFLICT DO NOTHING` atau penanganan pelanggaran unik **(V8: trigger yang terpicu oleh `ON CONFLICT`)**. Trigger penolak juga berlaku bagi pemilik skema, sehingga migrasi tidak dapat mengubah baris T/R/L tanpa langkah luar biasa (§11.4).

Hak `privacy_worker` atas T = kolom ID, FK subjek, `created_at`, dan `data_key_id` `[DOK: DD §0.6 A]`. Daftar kolom per tabel diturunkan dari DD saat migrasi ditulis.

### 4.6 Kelas R (Riwayat status)

Contoh: `refund_status_event` `[DOK: DD A14.2, §0.4 STD-R]`.

```sql
CREATE TABLE app.refund_status_event (
  id               uuid        NOT NULL,
  refund_id        uuid        NOT NULL,
  version          integer     NOT NULL,
  from_status      text        NULL,
  to_status        text        NOT NULL,
  reason_code      text        NULL,
  note_enc         bytea       NULL,
  note_data_key_id uuid        NULL,
  actor_type       text        NOT NULL,
  actor_account_id uuid        NULL,
  actor_partner_id uuid        NULL,
  correlation_id   uuid        NOT NULL,
  created_at       timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_refund_status_event PRIMARY KEY (id),
  CONSTRAINT fk_refund_status_event_refund_id FOREIGN KEY (refund_id) REFERENCES app.refund (id),
  CONSTRAINT fk_refund_status_event_note_data_key_id FOREIGN KEY (note_data_key_id) REFERENCES app.data_key (id),
  CONSTRAINT fk_refund_status_event_actor_account_id FOREIGN KEY (actor_account_id) REFERENCES app.account (id),
  CONSTRAINT fk_refund_status_event_actor_partner_id FOREIGN KEY (actor_partner_id) REFERENCES app.partner (id),
  CONSTRAINT uq_refund_status_event_refund_id_version UNIQUE (refund_id, version),             -- AB-36
  CONSTRAINT uq_refund_status_event_refund_id_version_to_status UNIQUE (refund_id, version, to_status), -- sasaran FK proyeksi (§4.7)
  CONSTRAINT ck_refund_status_event_version CHECK (version >= 1),
  CONSTRAINT ck_refund_status_event_from_status CHECK ((version = 1) = (from_status IS NULL)),
  CONSTRAINT ck_refund_status_event_to_status CHECK (to_status IN ('processing','succeeded','failed','needs_review')),
  CONSTRAINT ck_refund_status_event_note CHECK ((note_enc IS NULL) = (note_data_key_id IS NULL)),
  CONSTRAINT ck_refund_status_event_note_enc_format CHECK (note_enc IS NULL
    OR (octet_length(note_enc) >= 29 AND get_byte(note_enc, 0) = 1)),
  CONSTRAINT ck_refund_status_event_actor_type CHECK (actor_type IN
    ('patient','health_worker','rs_admin','partner_admin','partner_system','payment_gateway','courier','system'))
);
COMMENT ON TABLE app.refund_status_event IS 'class:R module:pembayaran';
GRANT SELECT, INSERT ON app.refund_status_event TO rs_app;
GRANT SELECT (id, note_data_key_id) ON app.refund_status_event TO rs_privacy_worker;
-- trigger tg_refund_status_event_reject_ud dan tg_refund_status_event_reject_truncate seperti §4.5
```
Varian RME mengikuti STD-R varian RME `[DOK: DD §0.4]` ditambah RLS (§5).

### 4.7 Kelas P (Proyeksi)

Contoh: `refund_state` `[DOK: DD A14.3, §0.4 STD-P]`.

```sql
CREATE TABLE app.refund_state (
  refund_id  uuid        NOT NULL,
  status     text        NOT NULL,
  version    integer     NOT NULL,
  updated_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pk_refund_state PRIMARY KEY (refund_id),
  CONSTRAINT fk_refund_state_refund_id FOREIGN KEY (refund_id) REFERENCES app.refund (id),
  CONSTRAINT fk_refund_state_refund_id_version_status FOREIGN KEY (refund_id, version, status)
    REFERENCES app.refund_status_event (refund_id, version, to_status),       -- usulan [KEPUTUSAN-142]
  CONSTRAINT ck_refund_state_status CHECK (status IN ('processing','succeeded','failed','needs_review')),
  CONSTRAINT ck_refund_state_version CHECK (version >= 1)
);
COMMENT ON TABLE app.refund_state IS 'class:P module:pembayaran';
GRANT SELECT, INSERT, UPDATE ON app.refund_state TO rs_app;     -- tanpa DELETE [DOK: ADR-008]
```

Jalur tulis (ADR-008 aturan status 2) `[DOK: ADR-008]`: `INSERT` event `version = n+1`, lalu `UPDATE app.refund_state SET status = $s, version = $n + 1, updated_at = now() WHERE refund_id = $id AND version = $n`. Nol baris ter-update berarti kalah balapan, sehingga transaksi dibatalkan dan dievaluasi ulang.

**Usulan FK proyeksi ke riwayat** `[KEPUTUSAN-142]`: FK komposit `(<entitas>_id, version, status)` ke `UQ (<entitas>_id, version, to_status)` di tabel riwayat membuat proyeksi **tidak dapat menunjuk status yang tidak pernah tercatat di riwayat**. Pembandingan harian ADR-008 butir 4 tetap dibutuhkan untuk proyeksi yang tertinggal versi. Biayanya satu index unik tambahan per tabel riwayat. Ini penambahan constraint di luar DD; diterima review DBA putaran 1 (§14 F-P06).

### 4.8 Kelas O (Operasional)

Contoh: `session_revocation` `[DOK: DD A1.4]`.

```sql
CREATE TABLE app.session_revocation (
  id             uuid        NOT NULL,
  account_id     uuid        NOT NULL,
  idp_session_id text        NOT NULL,
  reason_code    text        NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  expires_at     timestamptz NOT NULL,
  CONSTRAINT pk_session_revocation PRIMARY KEY (id),
  CONSTRAINT fk_session_revocation_account_id FOREIGN KEY (account_id) REFERENCES app.account (id),
  CONSTRAINT uq_session_revocation_idp_session_id UNIQUE (idp_session_id),
  CONSTRAINT ck_session_revocation_reason_code CHECK (reason_code IN
    ('logout','admin_revoke','account_deactivated','role_changed','factor_reset','email_changed','user_revoke'))
    -- factor_reset sejak 20261205600000 (KEPUTUSAN-1023); email_changed sejak 20261207900000 (US-105 AC4d);
    -- user_revoke sejak 20261213100000 (US-110, KEPUTUSAN-1740)
);
CREATE INDEX ix_session_revocation_expires_at ON app.session_revocation (expires_at);
COMMENT ON TABLE app.session_revocation IS 'class:O module:identitas';
GRANT SELECT, INSERT, UPDATE, DELETE ON app.session_revocation TO rs_app;
```
Tabel operasional berisi data pribadi menambah `GRANT SELECT, DELETE ... TO rs_privacy_worker` `[DOK: DD §0.6 A]`.

Pengaturan penyimpanan tabel O yang sering di-update/dihapus (`job`, `rme_job`, ketiga outbox, `queue_board`, `inventory_hold`), nilai awal `[KEPUTUSAN-109]` **(V8: nama parameter penyimpanan per tabel)**, divalidasi uji beban NFR-CAP-04:
```sql
ALTER TABLE app.job SET (autovacuum_vacuum_scale_factor = 0.02, autovacuum_analyze_scale_factor = 0.02);
```
`fillfactor` tidak diturunkan dulu: perubahan `status` mengubah keanggotaan partial index `WHERE status = 'queued'`, sehingga pembaruan *heap-only* tidak dapat diharapkan **(V8)**.

**Kelas OH (outbox audit)** `[DOK: DD A19.1, C6.5]`:
```sql
GRANT INSERT ON app.audit_outbox TO rs_app, rs_privacy_worker;         -- INSERT saja [DOK: ADR-009 butir 2]
GRANT SELECT, DELETE ON app.audit_outbox TO rs_audit_relay;
```
Karena role aplikasi tidak punya `SELECT`, kode tidak boleh memakai `INSERT ... RETURNING` di tabel ini **(V8: `RETURNING` memerlukan hak `SELECT`)**; test integrasi pustaka audit menjalankan penulisan dengan role `rs_app` sungguhan.

### 4.9 Kelas L (Log)

Contoh: `order_follow_up_flag` `[DOK: DD A8.11]`.

```sql
CREATE TABLE app.order_follow_up_flag (
  id               uuid        NOT NULL,
  created_at       timestamptz NOT NULL DEFAULT now(),
  patient_order_id uuid        NOT NULL,
  flag_type        text        NOT NULL,
  CONSTRAINT pk_order_follow_up_flag PRIMARY KEY (id),
  CONSTRAINT fk_order_follow_up_flag_patient_order_id FOREIGN KEY (patient_order_id) REFERENCES app.patient_order (id),
  CONSTRAINT ck_order_follow_up_flag_flag_type CHECK (flag_type IN
    ('partner_delivery_failing','home_visit_closed_unconfirmed'))
);
CREATE INDEX ix_order_follow_up_flag_flag_type_created_at ON app.order_follow_up_flag (flag_type, created_at);
COMMENT ON TABLE app.order_follow_up_flag IS 'class:L module:pemesanan log_category:<ditetapkan bersama PT-24>';

GRANT SELECT, INSERT ON app.order_follow_up_flag TO rs_app;
GRANT SELECT (id, created_at, patient_order_id) ON app.order_follow_up_flag TO rs_privacy_worker;
GRANT DELETE ON app.order_follow_up_flag TO rs_privacy_worker;          -- dibatasi trigger penjaga

CREATE TRIGGER tg_order_follow_up_flag_reject_update
  BEFORE UPDATE ON app.order_follow_up_flag
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_order_follow_up_flag_reject_truncate
  BEFORE TRUNCATE ON app.order_follow_up_flag
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_order_follow_up_flag_guard_delete
  BEFORE DELETE ON app.order_follow_up_flag
  FOR EACH ROW EXECUTE FUNCTION util.fn_guard_log_delete('<kategori PT-24>', 'created_at', '{}', 'rs_privacy_worker');  -- end_action: PT-24
```
Penjaga `DELETE` memakai trigger **tingkat baris**, karena masa retensi dinilai per baris `[DOK: DD §0.6 A]` `[DOK: ADR-013 §5]` `[KEPUTUSAN-95]`. Penghapusan dilakukan bertahap dalam batch kecil, dicatat E-16 lewat `audit_outbox`, dan dirangkum di `retention_run` `[DOK: DD §0.6, §D.2]`. `retention_run` sendiri: `rs_privacy_worker` S, I `[DOK: DD §0.6 A]`.

### 4.10 Kelas MK (`data_key`, `rme_data_key`)

Struktur kolom di DD A19.7 dan C6.4. Fisik `[DOK: DD A19.7]` `[KEPUTUSAN-66]` `[KEPUTUSAN-96]`:

```sql
CREATE FUNCTION util.fn_data_key_one_way()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog
AS $$
BEGIN
  IF OLD.shredded_at IS NOT NULL THEN                          -- DEK yang sudah dimusnahkan tidak dapat diubah siapa pun
    RAISE EXCEPTION 'data_key_shredded: id=% immutable', OLD.id USING ERRCODE = 'insufficient_privilege';
  END IF;
  IF NEW.id IS DISTINCT FROM OLD.id
     OR NEW.created_at IS DISTINCT FROM OLD.created_at
     OR NEW.container_type IS DISTINCT FROM OLD.container_type
     OR NEW.container_id IS DISTINCT FROM OLD.container_id
     OR NEW.retention_category IS DISTINCT FROM OLD.retention_category
     OR NEW.retention_anchor_at IS DISTINCT FROM OLD.retention_anchor_at THEN
    RAISE EXCEPTION 'immutable_violation: data_key id=% column not updatable', OLD.id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  IF pg_has_role(TG_ARGV[0], 'MEMBER') THEN                     -- TG_ARGV[0] = role pekerja privasi; pemusnahan (S-N3)
    IF NEW.wrapped_dek IS NOT NULL OR NEW.shred_reason IS NULL
       OR NEW.kek_ref IS DISTINCT FROM OLD.kek_ref THEN
      RAISE EXCEPTION 'immutable_violation: invalid shred on data_key id=%', OLD.id
        USING ERRCODE = 'insufficient_privilege';
    END IF;
    NEW.shredded_at := now();                                   -- waktu pemusnahan dari server
    RETURN NEW;
  ELSIF pg_has_role(TG_ARGV[1], 'MEMBER') THEN                  -- TG_ARGV[1] = role rotasi kunci; bungkus ulang (cadangan)
    IF NEW.wrapped_dek IS NULL OR NEW.shredded_at IS NOT NULL OR NEW.shred_reason IS NOT NULL THEN
      RAISE EXCEPTION 'immutable_violation: invalid rewrap on data_key id=%', OLD.id
        USING ERRCODE = 'insufficient_privilege';
    END IF;
    RETURN NEW;
  END IF;
  RAISE EXCEPTION 'immutable_violation: UPDATE on data_key rejected' USING ERRCODE = 'insufficient_privilege';
END;
$$;

CREATE TRIGGER tg_data_key_one_way BEFORE UPDATE ON app.data_key
  FOR EACH ROW EXECUTE FUNCTION util.fn_data_key_one_way('rs_privacy_worker', 'rs_key_rotation');
-- database rme: ... ON app.rme_data_key ... util.fn_data_key_one_way('rme_privacy_worker', 'rme_key_rotation')
CREATE TRIGGER tg_data_key_reject_delete BEFORE DELETE ON app.data_key
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();
CREATE TRIGGER tg_data_key_reject_truncate BEFORE TRUNCATE ON app.data_key
  FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification();

COMMENT ON TABLE app.data_key IS 'class:MK module:platform';
GRANT SELECT, INSERT ON app.data_key TO rs_app;
GRANT SELECT ON app.data_key TO rs_privacy_worker;
GRANT UPDATE (wrapped_dek, shredded_at, shred_reason) ON app.data_key TO rs_privacy_worker;   -- [SRC-35]
GRANT SELECT (id, wrapped_dek, kek_ref, shredded_at) ON app.data_key TO rs_key_rotation;
GRANT UPDATE (wrapped_dek, kek_ref) ON app.data_key TO rs_key_rotation;
```
- CHECK DD `(wrapped_dek IS NULL) = (shredded_at IS NOT NULL)` tetap berlaku; trigger mengisi `shredded_at` sehingga CHECK terpenuhi dalam statement yang sama dengan `wrapped_dek = NULL` `[DOK: DD A19.7]`.
- `rs_key_rotation` tidak punya role login tetap; anggota dinamis hanya diterbitkan saat prosedur bungkus ulang (§7.3). Cara utama rotasi KEK adalah versi kunci OpenBao Transit yang tetap dapat membuka DEK lama selama versinya di atas `min_decryption_version` `[SRC-222]` `[KEPUTUSAN-79]`.
- `retention_category` dan `retention_anchor_at` yang boleh `NULL` di DD tetapi tidak dapat diisi belakangan (F-P04): diisi sekali lewat tabel acuan terpisah (§4.12, berlaku setelah CR-014). Trigger satu arah di atas tetap menolak perubahan kedua kolom di `data_key`.
- Versi RME (`rme_data_key`) memakai fungsi yang sama dengan `rme_privacy_worker` dan `rme_key_rotation`, ditambah kebijakan RLS per role (§5.3).

### 4.11 Ringkasan trigger per kelas

| Kelas | Trigger | Sumber |
| --- | --- | --- |
| M, MS, P | Tanpa trigger penolak; hak `DELETE` tidak diberikan. Pola berlaku-mulai memakai `fn_effective_row_lock` | `[DOK: DD §0.3, §0.8]` |
| T, R | `reject_ud` (statement) + `reject_truncate` (statement) | `[DOK: DD §0.3]`, `[SRC-40]` |
| L | `reject_update` (statement) + `reject_truncate` (statement) + `guard_delete` (baris) | `[DOK: DD §0.6]`, `[DOK: ADR-013 §5]` |
| MK | `one_way` (baris) + `reject_delete` + `reject_truncate` | `[KEPUTUSAN-66]` |
| O, OH | Tanpa trigger | `[DOK: DD §0.3]` |
| A (`audit_event`, `audit_event_subject`, `audit_event_key`, `audit_chain_anchor`, `audit_chain_verification`, `audit_archive_manifest`) | `reject_ud` + `reject_truncate` (statement), juga di setiap partisi (§6.2); di tabel induk terpartisi ditambah `reject_ud_row` tingkat baris (§6.1) | `[DOK: ADR-009 butir 4]` |
| Pola berlaku-mulai (M) | `effective_lock` (baris, UPDATE) + `no_backdate` (baris, INSERT) | `[DOK: DD §0.8]`, `[KEPUTUSAN-159]` |
| `consent_text_version` | Ditambah `published_lock` (baris, UPDATE) | `[KEPUTUSAN-154]` |
| `consent_item` | `published_lock` (baris, INSERT dan UPDATE) | `[KEPUTUSAN-154]` |
| `patient` | `profile_confirmed_once` (baris, UPDATE kolom `profile_confirmed_at`): konfirmasi data diri satu arah, tidak dapat dikosongkan atau diubah setelah terisi | `[KEPUTUSAN-525]` |
| `corporate_access_recovery_approval` (T) | Ditambah `server_time` (baris, BEFORE INSERT, `app.fn_car_approval_server_time`): `created_at := now()`, awal masa tunggu eksekusi tidak dapat dimundurkan pemanggil (pola `fn_journal_server_time`) | `[KEPUTUSAN-931]`, `[KEPUTUSAN-786]` |
| `corporate_access_recovery_request_state` (P) | Ditambah `execute_waiting` (baris, BEFORE INSERT OR UPDATE OF status, `app.fn_car_state_execute_waiting`): status `executed` ditolak (23514 `ck_car_state_execute_waiting`) bila persetujuan terikat dibuat kurang dari 24 jam lalu menurut jam server; nilai konfigurasi yang lebih panjang ditegakkan aplikasi (migrasi `20261205100000`) | `[KEPUTUSAN-942]` |
| `corporate_access_recovery_peer_response` (T) | Ditambah `witness_tenure` (baris, BEFORE INSERT, `app.fn_car_peer_response_witness_tenure`): jawaban `confirm` ditolak (23514 `ck_car_peer_response_witness_tenure`) bila keanggotaan rekan tidak aktif (sejak `20261205300000`) atau `recorded_at` keanggotaan tidak lebih awal dari `recorded_at` permintaan (jam server, sejak `20261205400000`); `reject` tidak dibatasi (migrasi `20261205200000`) | `[KEPUTUSAN-951]`, `[KEPUTUSAN-966]`, `[USER]` Q-06 (KEPUTUSAN-920) |
| `corporate_access_recovery_request` (T) | Ditambah `created_at_not_future` (baris, BEFORE INSERT, `app.fn_car_request_created_at_not_future`): `created_at` lebih dari 5 menit di depan jam server ditolak (23514 `ck_car_request_created_at_not_future`) (migrasi `20261205300000`). Ditambah `server_time` (baris, BEFORE INSERT, `app.fn_recorded_at_server_time`): `recorded_at := now()` (migrasi `20261205400000`) | `[KEPUTUSAN-963]`, `[KEPUTUSAN-966]` |
| `corporate_member` (M) | Ditambah `identity_immutable` (baris, BEFORE UPDATE, `app.fn_corporate_member_identity_immutable`): perubahan `id`, `created_at`, `created_by`, `account_id`, `corporate_client_id` ditolak untuk semua role (42501 `immutable_violation`); hak UPDATE tingkat tabel `rs_app` tetap karena `LOCK TABLE` mensyaratkannya (SRC-1710) (migrasi `20261205300000`). Sejak `20261205400000` juga `recorded_at` dan pembalikan hapus lunak ditolak, ditambah `server_time` (baris, BEFORE INSERT, `app.fn_recorded_at_server_time`): `recorded_at := now()` | `[KEPUTUSAN-962]`, `[KEPUTUSAN-966]` |
| `corporate_access_recovery_flag_state` (O) | Pengecualian "O tanpa trigger": `tg_car_flag_state_server_time` (baris, BEFORE INSERT OR UPDATE, `app.fn_car_flag_state_server_time`): `enabled_at := now()` pada transisi mati->hidup (atau sisipan pertama yang hidup), dipertahankan selama tetap hidup, `NULL` saat mati; `id`, `created_at`, `singleton` tidak dapat diubah lewat UPDATE; nilai pemanggil selalu ditimpa sehingga `rs_app` (S, I, U, D standar kelas O) tidak dapat memundurkan waktu penyalaan (migrasi `20261205500000`; ditambahkan sesudah review DBA 07774a0 butir 1) | `[KEPUTUSAN-968]` |
| `corporate_access_recovery_execution` (T) | Ditambah `server_time` (baris, BEFORE INSERT, `app.fn_car_execution_server_time`): `created_at := now()`, acuan batas umur eksekusi 48 jam tidak dapat digeser pemanggil (migrasi `20261205600000`) | `[KEPUTUSAN-985]`, `[KEPUTUSAN-1024]` |
| `idp_provisioning_intent_status_event` (R) | Ditambah `terminal_final` (baris, BEFORE INSERT, `app.fn_idp_intent_event_terminal_final`): baris dengan `from_status` terminal (`succeeded`, `rejected`, `failed`) atau baris baru untuk niat yang riwayatnya sudah memuat `to_status` terminal ditolak (23514 `ck_idp_intent_event_terminal_final`), berlaku juga bagi pemilik (migrasi `20261205600000`). Sejak `20261205700000` fungsinya diganti dengan rantai versi ketat: (a) bila (niat, versi) sudah ada, baris diteruskan ke UQ `uq_idp_intent_event_intent_id_version` (ON CONFLICT DO NOTHING = 0 baris, INSERT biasa = 23505; AB-36), (b) pemeriksaan terminal di atas, (c) event pertama versi 1, selain itu versi = max+1 dan `from_status` = `to_status` versi max (23514 `ck_idp_intent_event_version_chain`). Koreksi atas klaim versi `20261205600000` ("dua transaksi bersamaan ... ditutup UQ (niat, versi)"): klaim itu tidak benar tanpa (c), karena transaksi bersnapshot lama dapat menyisipkan versi berikutnya sesudah hasil terminal yang tidak terlihat olehnya, dan pemeriksaan terminal mendahului arbitrase ON CONFLICT (review keamanan K-2, K-3; DBA S1). Dengan (c), sisipan bersnapshot lama hanya dapat memakai versi max+1 menurut snapshot-nya dan bertabrakan dengan UQ yang memeriksa baris ter-commit; tanpa kunci tambahan | `[KEPUTUSAN-1024]`, `[KEPUTUSAN-1031]` |
| `idp_wa_reset_admission` (T) | Ditambah `server_time` (baris, BEFORE INSERT, `app.fn_idp_reset_admission_server_time`): `created_at := now()`, tiket penerimaan batas harian reset tidak dapat dimundurkan keluar jendela 24 jam (migrasi `20261206300000`) | `[KEPUTUSAN-1191]` |
| `idp_provisioning_intent_state` (P) | Ditambah `forward_only` (baris, BEFORE UPDATE, `app.fn_idp_intent_state_forward_only`): UPDATE yang mengganti `idp_provisioning_intent_id`, berangkat dari status terminal, atau tidak menaikkan `version` tepat satu ditolak (23514 `ck_idp_intent_state_forward_only`), berlaku juga bagi pemilik. FK komposit ke riwayat saja meloloskan proyeksi yang dimundurkan ke versi lama yang ada (migrasi `20261205700000`, review keamanan K-1) | `[KEPUTUSAN-1032]` |
| `corporate_participant` (M) | Ditambah `identity_immutable` (baris, BEFORE UPDATE, `app.fn_corporate_participant_identity_immutable`, pola `corporate_member`): perubahan `id`, `created_at`, `created_by`, `corporate_client_id` dan pembalikan hapus lunak (`deleted_at` terisi menjadi NULL) ditolak untuk semua role (42501 `immutable_violation`); peserta tidak dapat dipindah ke perusahaan lain dan tidak ada pemulihan (migrasi `20261207100000`, CR-051 P1) | `[KEPUTUSAN-1426]` |
| `corporate_participant_group` (M) | Ditambah `identity_immutable` (baris, BEFORE UPDATE, `app.fn_corporate_participant_group_identity_immutable`, pola `corporate_participant`): perubahan `id`, `created_at`, `created_by`, `corporate_client_id` dan pembalikan hapus lunak ditolak untuk semua role (42501 `immutable_violation`); grup tidak dapat dipindah ke perusahaan lain (migrasi `20261207300000`, CR-051 P3) | `[KEPUTUSAN-1426]` |
| `corporate_participant_group_member` (M) | Ditambah `identity_immutable` (baris, BEFORE UPDATE, `app.fn_corporate_participant_group_member_identity_immutable`): perubahan `id`, `created_at`, `created_by`, `corporate_client_id`, `corporate_participant_group_id`, `corporate_participant_id` dan pembalikan hapus lunak ditolak untuk semua role; keanggotaan tidak dapat dipindah ke grup, peserta, atau perusahaan lain (FK komposit tenant tetap berlaku untuk INSERT) (migrasi `20261207300000`, CR-051 P3) | `[KEPUTUSAN-1426]`, `[KEPUTUSAN-1500]` |
| `bank_statement_entry_status_event`, `b2b_payment_allocation_status_event` (R) | Ditambah `chain` (baris, BEFORE INSERT, `app.fn_payment_record_status_chain('<alias>')`): versi naik tepat satu dari status proyeksi, transisi hanya tabel status bersama, dan empat mata (event pertama oleh pencatat; keputusan oleh akun selain pelaku event sebelumnya) (23514 `ck_<alias>_version_chain`, `ck_<alias>_four_eyes`) (migrasi `20261207950000`, US-1910; rincian DD A20) | `[KEPUTUSAN-1540]`, `[KEPUTUSAN-1545]`, UP-84 |
| `bank_statement_entry_state`, `b2b_payment_allocation_state` (P) | Ditambah `forward_only` (baris, BEFORE UPDATE). Alokasi ditambah `limits` (baris, BEFORE INSERT OR UPDATE, `app.fn_b2b_pay_alloc_state_limits`): alokasi baru hanya dari mutasi Berlaku ke invoice Terbit dan dalam batas sisa mutasi dan sisa invoice, mengunci proyeksi mutasi lalu invoice (`FOR UPDATE`) hanya saat INSERT; perubahan status hanya mengunci invoice (jumlah hidup tidak bertambah), supaya urutan kunci keputusan (alokasi lalu invoice) tidak membentuk siklus deadlock dengan alokasi baru (review US-1910). Mutasi ditambah `no_live_allocations`. UQ parsial kunci mutasi hidup `uqp_bank_stmt_state_key_live` (adendum ADR-029 butir 3). `b2b_invoice_state` ditambah `payment_guard` (Lunas = alokasi Berlaku penuh; pembatalan ditolak bila ada alokasi hidup) (migrasi `20261207950000`) | `[KEPUTUSAN-1542]`, `[KEPUTUSAN-1547]`, `[KEPUTUSAN-1327]` |
| `participant_import_batch` (L) | Ditambah `server_time` (baris, BEFORE INSERT, `app.fn_participant_import_batch_server_time`): `created_at := now()`, acuan retensi catatan impor peserta tidak dapat digeser pemanggil (migrasi `20261208200000`, CR-051 P5) | `[KEPUTUSAN-786]` (pola jam server); usulan KEPUTUSAN CR-051 P5 |
| `corporate_invitation_status_event` (R), `corporate_invitation_state` (P) | Ditambah `version_chain` (baris, BEFORE INSERT, `app.fn_corp_inv_status_event_version_chain`): event pertama versi 1, versi baru = max+1 dengan `from_status` = status pendahulu (23514 `ck_corp_inv_status_event_version_chain`); status final (`accepted`, `declined`, `cancelled`) tanpa penerus lewat CHECK `from_status`. Proyeksi ditambah `forward_only` (baris, BEFORE INSERT OR UPDATE, `app.fn_corp_inv_state_forward_only`): lahir di versi 1, lalu maju tepat satu versi tanpa berpindah undangan, perusahaan, pesanan, atau peserta (migrasi `20261209400000`, US-1908, pola KEPUTUSAN-1031/1032) | `[DOK: ADR-028 butir 2]` |
| `corporate_order_attendance` (T) | Ditambah `guard` (baris, BEFORE INSERT, `app.fn_co_attendance_guard`, SECURITY INVOKER): kehadiran hanya untuk pesanan Terjadwal/Selesai (23514 `ck_co_attendance_order_status`), sejak hari layanan menurut zona waktu jadwal (23514 `ck_co_attendance_service_day`), dan catatan sumber `partner` hanya dari rekanan pelaksana pesanan (23514 `ck_co_attendance_executing_partner`) (migrasi `20261217700000`, US-1912/US-1917 AC4) | `[KEPUTUSAN-1788]` |
| `corporate_result_summary` (T) | Ditambah `guard` (baris, BEFORE INSERT, `app.fn_co_result_summary_guard`, SECURITY INVOKER): ringkasan hanya untuk pesanan Terjadwal/Selesai (23514 `ck_co_result_summary_order_status`) dan sejak hari layanan menurut zona waktu jadwal (23514 `ck_co_result_summary_service_day`) (migrasi `20261225200000`, US-1914) | `[KEPUTUSAN-1789]` |
| `lab_result` (T) | Ditambah `corporate_guard` (baris, BEFORE INSERT, `app.fn_lab_result_corporate_guard`, SECURITY INVOKER), hanya untuk baris sasaran peserta korporat: rekanan = pelaksana pesanan (23514 `ck_lab_result_corporate_executing_partner`), pesanan Terjadwal/Selesai (23514 `ck_lab_result_corporate_order_status`), peserta beku tidak dihapus atau dianonimkan (23514 `ck_lab_result_corporate_participant_live`; hanya menolak wadah baru: hasil yang sudah tersimpan tetap milik akun pasien tertaut dan DEK-nya tidak dimusnahkan karena penghapusan peserta, KEPUTUSAN-3963, TD-2704); pesanan atau peserta yang tidak ada diserahkan ke FK `fk_lab_result_corporate_order_participant` (migrasi `20261227410000`, US-1915) | `[DOK: ADR-014 butir 3]`, `[DOK: ADR-028 butir 1]` |
| `order_parameter_snapshot` (T) | Ditambah `pb01_scope` (baris, BEFORE INSERT, `app.fn_order_parameter_snapshot_pb01_scope`, SECURITY INVOKER): salinan PB-01 berlingkup `patient_order.order_kind` milik harga terkuncinya (23514 `ck_order_parameter_snapshot_pb01_scope`); baris PB-02/PB-03 lolos, harga terkunci yang tidak ada diserahkan ke FK `fk_order_parameter_snapshot_order_price_lock_id` (migrasi `20261229100000`, TD-2805, §18) | `[DOK: DD A8.8]`, AB-17 |
| `tax_rate` (M, berlaku-mulai) | Ditambah `update_cancel_only` (baris, BEFORE UPDATE, `app.fn_tax_rate_cancel_only`, berjalan sesudah `effective_lock` menurut urutan nama): UPDATE hanya pembatalan satu arah (`deleted_at` dari NULL menjadi terisi) dengan `deleted_by` dan `delete_reason`; `id`, `created_at`, `created_by`, `tax_code`, `rate_bp`, `effective_from` tidak dapat diubah; baris yang sudah dibatalkan tidak dapat di-UPDATE (tanpa pengaktifan kembali); berlaku juga bagi pemilik (42501 `tax_rate_cancel_only`/`tax_rate_cancelled`) (migrasi `20261213500000`, US-812 AC4) | Review keamanan EN-24 K-2 (TD-123) |

Pengecualian hak per kolom `rs_app` (A32-T13, `[KEPUTUSAN-932]`): `corporate_access_recovery_request_state` (P) mendapat `UPDATE` hanya atas `(status, version, verification_id, verification_outcome, approval_id, updated_at)` dan `corporate_access_recovery_cancel_token` (O) hanya atas `(used_at)`, bukan `UPDATE` tingkat tabel templat kelasnya. Sejak A32-T14 B8a (migrasi `20261206500000`), `corporate_access_recovery_notice_delivery` (O) juga hanya atas `(sent_at)`. Pemeriksaan kelas `uji_kelas_app` (T-06, `db/test/lib.sql`) mencantumkan ketiga tabel secara eksplisit. Sejak CR-048 B48-T5 (migrasi `20261206900000`), `idp_phone_pending` (O) tidak mendapat `UPDATE` sama sekali (`rs_app` S, I, D; baris tidak pernah diubah, `[KEPUTUSAN-1352]`) dan juga dicantumkan di `uji_kelas_app`. Akibatnya penyapu barisnya tidak memakai `FOR UPDATE SKIP LOCKED` (butuh hak UPDATE).

### 4.12 Tabel acuan retensi DEK sekali-isi (berlaku setelah CR-014)

Keputusan orkestrator atas F-P04: opsi utama reviewer, yaitu tabel sekali-isi. Ini perubahan DD yang dicatat sebagai CR-014; desain fisik di bawah **baru berlaku setelah CR-014 disetujui di gate Tahap 5** `[KEPUTUSAN-155]`. Memberi `rs_app` hak `UPDATE` atas `data_key` ditolak, karena bertentangan dengan DD §0.6 A, A19.7, ADR-013 §5, dan KEPUTUSAN-66.

```sql
CREATE TABLE app.data_key_retention_anchor (
  data_key_id         uuid        NOT NULL,
  retention_category  text        NOT NULL,
  retention_anchor_at timestamptz NOT NULL,
  created_at          timestamptz NOT NULL DEFAULT now(),
  created_by          uuid        NULL,
  CONSTRAINT pk_data_key_retention_anchor PRIMARY KEY (data_key_id),          -- sekali per DEK
  CONSTRAINT fk_data_key_retention_anchor_data_key_id FOREIGN KEY (data_key_id) REFERENCES app.data_key (id),
  CONSTRAINT fk_data_key_retention_anchor_created_by FOREIGN KEY (created_by) REFERENCES app.account (id)
);
CREATE INDEX ix_data_key_retention_anchor_category_anchor
  ON app.data_key_retention_anchor (retention_category, retention_anchor_at);
COMMENT ON TABLE app.data_key_retention_anchor IS 'class:T module:platform alias:dk_ret_anchor';
GRANT SELECT, INSERT ON app.data_key_retention_anchor TO rs_app;
GRANT SELECT ON app.data_key_retention_anchor TO rs_privacy_worker;
-- trigger tg_data_key_retention_anchor_reject_ud dan _reject_truncate seperti §4.5

CREATE FUNCTION app.fn_data_key_retention_anchor_single_source()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog
AS $$
DECLARE
  v_anchor   timestamptz;
  v_category text;
BEGIN
  SELECT dk.retention_anchor_at, dk.retention_category INTO v_anchor, v_category
    FROM app.data_key dk WHERE dk.id = NEW.data_key_id;
  IF v_anchor IS NOT NULL THEN                                   -- acuan waktu sudah ada di data_key
    RAISE EXCEPTION 'retention_anchor_already_set: data_key id=%', NEW.data_key_id
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  IF v_category IS NOT NULL AND v_category IS DISTINCT FROM NEW.retention_category THEN
    RAISE EXCEPTION 'retention_category_mismatch: data_key id=%', NEW.data_key_id   -- kategori harus sama
      USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN NEW;
END;
$$;
CREATE TRIGGER tg_data_key_retention_anchor_single_source
  BEFORE INSERT ON app.data_key_retention_anchor
  FOR EACH ROW EXECUTE FUNCTION app.fn_data_key_retention_anchor_single_source();
```

Ketentuan:
- **Satu sumber acuan waktu per DEK**: `retention_anchor_at` diisi di `data_key` saat `INSERT` bila sudah diketahui, atau sekali di tabel ini bila baru diketahui kemudian (misalnya akhir sesi konsultasi). Trigger menolak baris acuan bila `data_key.retention_anchor_at` sudah terisi. Kategori boleh sudah diisi di `data_key` saat wadah dibuat; dalam hal itu baris acuan wajib memakai kategori yang sama. PK menolak pengisian kedua (review putaran 2 catatan 1).
- Acuan yang berlaku = `coalesce(data_key.retention_anchor_at, data_key_retention_anchor.retention_anchor_at)` (begitu pula kategori). **Acuan `NULL` berarti tidak memenuhi syarat retensi** (gagal-tertutup): job retensi tidak pernah memusnahkan DEK tanpa acuan.
- Metrik "jumlah DEK tanpa acuan yang berumur lebih dari 30 hari" (nilai awal) dikirim ke Prometheus dan diberi peringatan `[KEPUTUSAN-80]`, supaya wadah yang terlupa diisi acuannya terlihat.
- Kelas T: koreksi acuan yang salah tidak dapat dilakukan dengan `UPDATE`. Bila kelak diperlukan, polanya (misalnya baris koreksi) diusulkan lewat CR, bukan diakali.
- **Padanan RME** `app.rme_data_key_retention_anchor`: kolom sama ditambah `fasyankes_id uuid NOT NULL`; FK komposit `(fasyankes_id, data_key_id)` → `rme_data_key (fasyankes_id, id)` `[DOK: DD C]`; `created_by` FK → `rme_user`; RLS `ENABLE` + `FORCE` dengan kebijakan tenant untuk `rme_app`, `USING (true)` untuk `rme_privacy_worker` dan `rme_migration` (§5.3). Hak: `rme_app` S, I; `rme_privacy_worker` S. **`rme_worker` tidak diberi hak** atas tabel ini: kejadian yang menjadi acuan retensi RME (kunjungan selesai, versi rekam medis atau hasil lab tersimpan) ditulis `rme_app` dalam konteks tenant, dan webhook dari Ruang Sehat juga diproses sinkron oleh `rme_app` `[DOK: DD §0.6 C]`, sehingga acuan diisi `rme_app` dalam transaksi yang sama dengan kejadiannya. Memberi `rme_worker` hak tulis tanpa job yang jelas membutuhkannya akan memperluas role lintas tenant (RME-03). Bila kelak ada job yang membutuhkannya, hak ditambah lewat CR dengan kebijakan tenant per job (review putaran 2 catatan 1).

---

## 5. Row Level Security di RME

Dasar: semua tabel milik tenant di database `rme` memakai RLS dengan `FORCE ROW LEVEL SECURITY`, role aplikasi bukan pemilik dan tanpa `BYPASSRLS` `[SRC-34]` `[DOK: ADR-012 butir 6]` `[DOK: DD §0.6 C]`. Bentuk kebijakan per role diverifikasi ke halaman Row Security Policies `[DOK: DD §0.6 C]`; halaman itu sudah terdaftar sebagai SRC-34, tetapi kutipan yang tercatat baru mencakup `BYPASSRLS` dan `FORCE`. Karena itu sintaks `CREATE POLICY`, perilaku tanpa kebijakan (tolak semua), `USING` vs `WITH CHECK`, dan perlakuan pemeriksaan FK terhadap RLS ditandai **(V8)**.

### 5.1 Konteks tenant per transaksi

`[KEPUTUSAN-98]`:
- Nama pengaturan: `rme.fasyankes_id` (pengaturan buatan sendiri berawalan titik **(V8)**). Database `rme_audit` memakai nama yang sama (§5.6).
- Dipasang **hanya** dengan `SELECT set_config('rme.fasyankes_id', $1, true)` di awal transaksi. Argumen ketiga `true` berarti nilainya hanya berlaku sampai akhir transaksi **(V8)**, sehingga tidak terbawa ke pemakai koneksi berikutnya di pool (ancaman RME-02). `set_config` dipilih, bukan `SET LOCAL`, karena nilainya dapat diikat sebagai parameter query, bukan disusun sebagai teks SQL.
- Nilai `fasyankes_id` berasal dari sesi pengguna yang terautentikasi atau dari tanda tangan HMAC webhook yang terverifikasi, tidak pernah dari parameter permintaan `[DOK: ADR-012 butir 6]` `[DOK: DD C6.8]`.
- Di kode Rust, akses tabel tenant RME hanya lewat pembungkus `with_tenant_tx(pool, fasyankes_id, |tx| ...)` di crate `authz` `[KEPUTUSAN-74]`, yang membuka transaksi lalu memasang konteks. Test arsitektur di `verify.sh` menolak pemanggilan `set_config` dengan argumen ketiga selain `true`, `SET rme.` tanpa `LOCAL`, dan pembukaan transaksi langsung di repository RME `[KEPUTUSAN-82]`.

### 5.2 Fungsi konteks dan kegagalan tertutup

```sql
CREATE FUNCTION util.fn_current_fasyankes_id()
RETURNS uuid
LANGUAGE sql
STABLE
AS $$ SELECT NULLIF(pg_catalog.current_setting('rme.fasyankes_id', true), '')::uuid $$;
REVOKE ALL ON FUNCTION util.fn_current_fasyankes_id() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION util.fn_current_fasyankes_id() TO rme_app, rme_worker;
GRANT USAGE ON SCHEMA util TO rme_app, rme_worker;
```
- Bila konteks belum dipasang, `current_setting(..., true)` mengembalikan `NULL` atau string kosong **(V8)**. `NULLIF` mengubah keduanya menjadi `NULL`, dan `fasyankes_id = NULL` tidak pernah benar, sehingga **tidak ada baris yang terlihat atau dapat ditulis** (H-12 "gagal-tertutup") `[DOK: 04-threat-model.md H-12]`. Nilai yang bukan UUID menghasilkan galat, juga tertutup.
- Fungsi tidak memasang `SET search_path` supaya dapat di-*inline* oleh planner **(V8)**; semua rujukannya berkualifikasi `pg_catalog`.
- Kebijakan memakai bentuk `(SELECT util.fn_current_fasyankes_id())` supaya nilai dihitung sekali per query **(V8)**.

### 5.3 Templat kebijakan

Contoh: `rme_user_role` `[DOK: DD C1.7]`.

```sql
ALTER TABLE app.rme_user_role ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.rme_user_role FORCE ROW LEVEL SECURITY;                      -- [SRC-34]

-- (1) Tenant: rme_app (dan rme_worker untuk tabel yang ia akses per job)
CREATE POLICY pol_rme_user_role_tenant ON app.rme_user_role
  AS PERMISSIVE FOR ALL TO rme_app
  USING      (fasyankes_id = (SELECT util.fn_current_fasyankes_id()))
  WITH CHECK (fasyankes_id = (SELECT util.fn_current_fasyankes_id()));

-- (2) Operator RME: hanya lima tabel onboarding + rme_data_key [DOK: DD §0.6 C]
CREATE POLICY pol_rme_user_role_operator ON app.rme_user_role
  AS PERMISSIVE FOR ALL TO rme_operator
  USING (true) WITH CHECK (true);                                            -- dipersempit M-24, lihat di bawah

-- (3) Pekerja privasi: lintas tenant, dibatasi hak per kolom [DOK: DD §0.6 C]
CREATE POLICY pol_rme_user_role_privacy ON app.rme_user_role
  AS PERMISSIVE FOR ALL TO rme_privacy_worker USING (true) WITH CHECK (true);

-- (4) Pemilik skema: FORCE juga berlaku bagi pemilik, sehingga migrasi data perlu kebijakan eksplisit
CREATE POLICY pol_rme_user_role_migration ON app.rme_user_role
  AS PERMISSIVE FOR ALL TO rme_migration USING (true) WITH CHECK (true);

GRANT SELECT, INSERT, UPDATE ON app.rme_user_role TO rme_app, rme_operator;
GRANT SELECT ON app.rme_user_role TO rme_privacy_worker;
```

Kebijakan per role `[KEPUTUSAN-98]`:

| Role | Bentuk kebijakan | Tabel |
| --- | --- | --- |
| `rme_app` | Tenant (`fasyankes_id` = konteks). Di `fasyankes`: `id` = konteks | Semua tabel ber-RLS yang ia akses |
| `rme_worker` | Tenant untuk tabel data; `USING (true) WITH CHECK (true)` hanya di `rme_job` dan `rme_integration_outbox` (antrean lintas tenant) | DD §0.6 C rincian `rme_worker` |
| `rme_auth` | `FOR SELECT USING (true)` di `rme_user` saja, dengan `GRANT SELECT (id, idp_subject, fasyankes_id, status)` | `[DOK: DD C1.6]` `[KEPUTUSAN-55]` |
| `rme_operator` | `USING (true)` di `fasyankes`, `fasyankes_location`, `rs_integration_credential`, `rme_user`, `rme_user_role`. Di `rme_data_key` dipersempit: `USING (container_type = 'rs_integration_credential') WITH CHECK (container_type = 'rs_integration_credential')`, karena operator hanya membuat DEK kredensial saat onboarding (review N03 b). Tanpa kebijakan dan tanpa hak di tabel klinis | `[DOK: ADR-012 butir 6]`, `[DOK: DD §0.6 C]` |
| `rme_privacy_worker` | `USING (true)` di tabel tempat ia punya hak; `rme_retention_run` S, I lintas tenant | `[DOK: DD §0.6 C, C6.10]` |
| `rme_key_rotation` | Di `rme_data_key` saja: `FOR ALL USING (shredded_at IS NULL) WITH CHECK (shredded_at IS NULL)`, dengan hak per kolom seperti §4.10 (review N03 a) | `[DOK: DD C6.4]`, `[KEPUTUSAN-96]` |
| `rme_worker` (pembersihan) | Kebijakan `FOR SELECT` dan `FOR DELETE` lintas tenant yang dibatasi `expires_at < now()` di tabel Operasional berumur (§5.7) | `[KEPUTUSAN-156]` |
| `rme_migration` | `USING (true) WITH CHECK (true)` di semua tabel ber-RLS | `[KEPUTUSAN-98]` |
| `rme_audit_relay` | — (`rme_audit_outbox` tanpa RLS) | `[DOK: DD C6.5]` |

Alasan kebijakan untuk `rme_migration`: dengan `FORCE`, pemilik tunduk pada RLS `[SRC-34]`, sehingga migrasi data tanpa kebijakan akan diam-diam tidak melihat baris. Pemilik tetap dapat mengubah kebijakan, jadi kebijakan eksplisit ini tidak menambah kemampuan, hanya membuatnya terlihat dan dapat direview. Migrasi apa pun yang menyentuh kebijakan RLS wajib direview DBA dan keamanan `[DOK: ADR-021 butir 4]`.

Tabel tanpa RLS di database `rme`: `terminology_code`, `rme_retention_policy` (acuan global) dan `rme_audit_outbox` (hak INSERT saja) `[DOK: DD C5.6, C6.9, C6.5]`. Test T-10 memastikan daftar ini tertutup.

**Batas hak Operator RME (M-24, terbuka).** Bentuk penegakannya di database diusulkan di Tahap 8 bersama M-24: `WITH CHECK` kebijakan `rme_operator` di `rme_user_role` hanya mengizinkan `role = 'facility_admin'` untuk fasyankes berstatus `onboarding` tanpa Admin Fasyankes aktif. Kebijakan yang membaca tabelnya sendiri dapat memicu galat rekursi kebijakan **(V8)**, sehingga pemeriksaan "belum ada admin aktif" kemungkinan memerlukan fungsi `SECURITY DEFINER` sempit. Belum diputuskan di dokumen ini `[DOK: 04-threat-model.md M-24]`.

### 5.4 Interaksi dengan FK komposit tenant

FK komposit `(fasyankes_id, <induk>_id)` `[DOK: DD C]` tetap menjadi pertahanan kedua bila RLS salah konfigurasi. Pemeriksaan integritas referensial di PostgreSQL disebut melewati RLS (halaman SRC-34, kutipan belum dicatat) **(V8)**; akibatnya FK tetap valid walaupun baris induk tidak terlihat oleh role, dan FK komposit mencegah rujukan ke baris tenant lain. Butir DD §D.4 (e) tetap terbuka (§13).

### 5.5 Test wajib RLS (bagian dari `verify.sh` langkah 2)

| ID | Test | Dasar |
| --- | --- | --- |
| T-10 | Setiap tabel di skema `app` database `rme`, kecuali daftar tertutup §5.3, punya RLS aktif dan `FORCE` (katalog `pg_class`) **(V8: nama kolom katalog)** | `[DOK: ADR-012 butir 6]` |
| T-11 | Untuk setiap tabel ber-RLS dan setiap role yang punya hak atasnya, ada kebijakan yang menyebut role itu (mencegah tolak-semua diam-diam) | `[KEPUTUSAN-98]` |
| T-12 | Isolasi per tabel: dua fasyankes sintetis; dengan konteks A, `SELECT` hanya baris A; `INSERT` dengan `fasyankes_id` B ditolak; `UPDATE`/`DELETE` baris B mengenai 0 baris | NFR-SEC-06 `[DOK: ADR-012 konsekuensi]` |
| T-13 | Gagal-tertutup: tanpa konteks dan dengan konteks string kosong, 0 baris terlihat dan `INSERT` ditolak; konteks bukan UUID menghasilkan galat | H-12 |
| T-14 | Kebocoran pool: pool berukuran 1; transaksi 1 memasang konteks A lalu commit; transaksi 2 di koneksi yang sama tanpa konteks melihat 0 baris | RME-02, H-12 |
| T-15 | Role lintas tenant: `rme_auth` gagal membaca kolom selain empat kolom pemetaan; `rme_worker` melihat semua baris antrean tetapi hanya baris tenant di tabel data; `rme_worker` dapat menghapus baris kedaluwarsa §5.7 lintas tenant tetapi tidak dapat menghapus baris yang belum kedaluwarsa atau membaca kolom selain `id` dan `expires_at`; `rme_operator` mendapat galat hak atas `rme_patient`, `rme_visit*`, `rme_medical_record*`, `rme_lab_*`, `satusehat_*` dan tidak melihat `rme_data_key` selain wadah `rs_integration_credential`; `rme_key_rotation` tidak melihat baris yang sudah dimusnahkan | RME-03, RME-04, `[DOK: DD §0.6 C]` |
| T-16 | FK komposit menolak rujukan lintas tenant walaupun dijalankan oleh `rme_migration` | `[DOK: DD C]` |
| T-17 | Database `rme_audit`: `rme_audit_tenant_reader` lewat tabel induk hanya melihat E-05 fasyankesnya; akses langsung ke partisi ditolak | AUD-04, §5.6 |

### 5.6 RLS di database audit RME

Dasar: `rme_audit_tenant_reader` membaca `audit_event` dan `audit_event_subject` dengan RLS per `tenant_id` dan `FORCE` `[DOK: DD §0.6 B]` `[DOK: ADR-012 butir 9]`. Perilaku RLS pada tabel terpartisi belum terverifikasi **(V8)**. Rancangan utama `[KEPUTUSAN-99]`:

```sql
-- database rme_audit
ALTER TABLE audit.audit_event ENABLE ROW LEVEL SECURITY;
ALTER TABLE audit.audit_event FORCE ROW LEVEL SECURITY;

CREATE POLICY pol_audit_event_tenant_reader ON audit.audit_event
  FOR SELECT TO rme_audit_tenant_reader
  USING (tenant_id = (SELECT util.fn_current_fasyankes_id()) AND event_code = 'e_05');
CREATE POLICY pol_audit_event_writer ON audit.audit_event
  FOR INSERT TO rme_audit_writer WITH CHECK (true);
CREATE POLICY pol_audit_event_reader ON audit.audit_event
  FOR SELECT TO rme_audit_reader, rme_audit_verifier USING (true);
CREATE POLICY pol_audit_event_migration ON audit.audit_event
  FOR ALL TO rme_audit_migration USING (true) WITH CHECK (true);

-- audit_event_subject tidak punya tenant_id (DD B3), sehingga dibatasi lewat event induknya;
-- subquery ikut tunduk pada RLS audit_event untuk role yang sama (V8)
CREATE POLICY pol_audit_event_subject_tenant_reader ON audit.audit_event_subject
  FOR SELECT TO rme_audit_tenant_reader
  USING (EXISTS (SELECT 1 FROM audit.audit_event e
                  WHERE e.event_id = audit_event_subject.event_id
                    AND e.recorded_at = audit_event_subject.recorded_at));
-- ditambah kebijakan writer/reader/verifier/migration seperti audit_event

GRANT SELECT ON audit.audit_event, audit.audit_event_subject TO rme_audit_tenant_reader;  -- induk saja, tanpa hak atas partisi

-- Fungsi konteks dibuat juga di database rme_audit (definisi sama dengan §5.2) (review N03 c)
GRANT USAGE ON SCHEMA util TO rme_audit_tenant_reader;
GRANT EXECUTE ON FUNCTION util.fn_current_fasyankes_id() TO rme_audit_tenant_reader;
```
Aplikasi RME memasang `set_config('rme.fasyankes_id', $1, true)` di setiap transaksi baca log akses dengan `rme_audit_tenant_reader_login`, dengan pola yang sama seperti §5.1.
- **Semua role yang menyentuh tabel ini perlu kebijakan**, bukan hanya `audit_tenant_reader`, karena RLS yang aktif berlaku untuk setiap role yang tidak melewatinya **(V8)**. DD §0.6 B hanya menyebut kebijakan untuk `audit_tenant_reader` (§14 F-P02).
- Filter `event_code = 'e_05'` mengikuti ADR-009 butir 8 dan PRD §7.5 (Admin Fasyankes membaca E-05 fasyankesnya) `[DOK: ADR-009 butir 8]`.
- Hak hanya diberikan pada tabel induk, sehingga partisi tidak dapat dibaca langsung. Apakah hak atas induk cukup untuk membaca baris partisi lewat induk **(V8)**.
- **Cadangan** bila T-17 menunjukkan RLS pada tabel terpartisi tidak memadai: fungsi `audit.fn_tenant_access_log(p_fasyankes_id uuid, p_from timestamptz, p_to timestamptz)` `SECURITY DEFINER`, hanya mengembalikan event E-05 tenant itu, dan `rme_audit_tenant_reader` hanya punya `EXECUTE` atas fungsi tersebut `[DOK: ADR-012 butir 9]`.
- Di `ruang_sehat_audit` RLS tidak diaktifkan; Auditor membaca lewat `rs_audit_reader` `[DOK: ADR-009 butir 8]`.

### 5.7 Pembersihan Operasional lintas tenant oleh `rme_worker`

DD §D.2 mewajibkan pembersihan baris kedaluwarsa `rme_inbound_event`, `rme_slot_hold`, dan `rme_upload_slot` `[DOK: DD §D]`. DD §0.6 C hanya memberi `rme_worker` hak `D` atas `rme_inbound_event`, dan tanpa hak `SELECT` atas kolom yang dipakai `WHERE` serta tanpa kebijakan RLS, hak itu pun tidak dapat dipakai. `[KEPUTUSAN-156]`:

| Tabel | Hak `rme_worker` | Status |
| --- | --- | --- |
| `rme_inbound_event` | `GRANT SELECT (id, expires_at)` + `D` (DD) | Pelengkap fisik hak DD §0.6 C (review N03 d) |
| `rme_slot_hold` | `GRANT SELECT (id, expires_at)` + `GRANT DELETE` | **Berlaku setelah CR-014** (review N04) |
| `rme_upload_slot` | `GRANT SELECT (id, bucket, object_key, expires_at)` + `GRANT DELETE`; worker juga menghapus objek terkait di object storage (ADR-018 butir 2) | **Berlaku setelah CR-014** (review N04) |

```sql
-- Pola untuk setiap tabel di atas (contoh rme_slot_hold)
CREATE POLICY pol_rme_slot_hold_worker_cleanup_select ON app.rme_slot_hold
  FOR SELECT TO rme_worker USING (expires_at < now());
CREATE POLICY pol_rme_slot_hold_worker_cleanup_delete ON app.rme_slot_hold
  FOR DELETE TO rme_worker USING (expires_at < now());
```
- Kebijakan `FOR SELECT` dipasang bersama `FOR DELETE`, karena `DELETE` yang membaca kolom di `WHERE` juga tunduk pada kebijakan `SELECT` **(V8)**.
- Kebijakan dibatasi `expires_at < now()`, sehingga `rme_worker` tidak dapat melihat atau menghapus penahanan dan slot unggah yang masih berlaku milik tenant mana pun; hak per kolom membatasi data yang terbaca ke ID dan waktu kedaluwarsa.
- Penghapusan dilakukan bertahap dalam batch kecil `[DOK: DD §D.2]`. Alternatif yang ditolak: pembersihan oleh `rme_app` per tenant, karena perlu iterasi semua fasyankes dengan konteks masing-masing hanya untuk menghapus baris teknis.
- Nama kebijakan terpanjang `pol_rme_upload_slot_worker_cleanup_select` = 41 byte.

---

## 6. Partisi `audit_event`, rantai hash, dan arsip

### 6.1 DDL induk

`audit_event` dan `audit_event_subject` dipartisi per bulan berdasarkan `recorded_at` dengan PK komposit yang memuat kunci partisi, karena constraint unik di tabel terpartisi wajib memuat semua kolom kunci partisi `[SRC-39]` `[KEPUTUSAN-56]` `[DOK: DD B1, B3]`. Sintaks deklaratif mengikuti halaman SRC-39; kutipan sintaksnya belum dicatat di register **(V8)**.

```sql
CREATE TABLE audit.audit_event (
  event_id            uuid        NOT NULL,
  recorded_at         timestamptz NOT NULL,
  seq                 bigint      NOT NULL,
  -- ... kolom lain persis DD B1 ...
  prev_hash           bytea       NOT NULL,
  event_hash          bytea       NOT NULL,
  CONSTRAINT pk_audit_event PRIMARY KEY (event_id, recorded_at),
  CONSTRAINT ck_audit_event_prev_hash CHECK (octet_length(prev_hash) = 32),
  CONSTRAINT ck_audit_event_event_hash CHECK (octet_length(event_hash) = 32)
  -- ... CHECK isi DD B1 (event_code, actor_type, outcome, subject_count) ...
) PARTITION BY RANGE (recorded_at);

CREATE INDEX ix_audit_event_recorded_at ON audit.audit_event (recorded_at DESC);
-- ... index DD B1 lainnya didefinisikan di induk; partisi mewarisinya otomatis (V8)
COMMENT ON TABLE audit.audit_event IS 'class:A module:audit';

-- Trigger tingkat baris di induk ikut terpasang di setiap partisi, sehingga UPDATE/DELETE
-- yang langsung menyasar partisi tetap tertolak walaupun trigger statement partisi hilang (V8) (review N09)
CREATE TRIGGER tg_audit_event_reject_ud_row
  BEFORE UPDATE OR DELETE ON audit.audit_event
  FOR EACH ROW EXECUTE FUNCTION util.fn_reject_modification();
-- padanan tg_audit_event_subject_reject_ud_row di audit.audit_event_subject

CREATE TABLE audit.audit_event_key (
  event_id    uuid        NOT NULL,
  seq         bigint      NOT NULL,
  recorded_at timestamptz NOT NULL,
  CONSTRAINT pk_audit_event_key PRIMARY KEY (event_id),
  CONSTRAINT uq_audit_event_key_seq UNIQUE (seq),
  CONSTRAINT ck_audit_event_key_seq CHECK (seq >= 1)
);
```
Panjang 32 byte untuk `prev_hash` dan `event_hash` mengikuti keluaran SHA-256 `[DOK: ADR-009 butir 5]`; jumlah byte SHA-256 sendiri **(V8)** (tidak ada SRC FIPS 180-4).

Hak `[DOK: DD §0.6 B]` (contoh Ruang Sehat; RME memakai awalan `rme_`):
```sql
GRANT INSERT ON audit.audit_event, audit.audit_event_subject, audit.audit_event_key, audit.audit_chain_anchor
  TO rs_audit_writer;
GRANT SELECT ON audit.audit_event, audit.audit_event_subject, audit.audit_event_key,
  audit.audit_chain_anchor, audit.audit_chain_verification, audit.audit_archive_manifest
  TO rs_audit_reader, rs_audit_verifier;
GRANT INSERT ON audit.audit_chain_verification TO rs_audit_verifier;
-- audit_archive_manifest: INSERT hanya oleh pemilik (rs_audit_migration) [DOK: DD §0.6 B]
```

### 6.2 Pembuatan partisi ke depan

Instruksi tahap ini menyebut pembuatan partisi "oleh job". Membuat partisi memerlukan hak pemilik atas tabel induk **(V8)**, padahal kredensial pemilik skema hanya tersedia pada langkah migrasi `[DOK: ADR-021 butir 4]` dan DD §0.6 B tidak memberi hak DDL ke role runtime mana pun. Karena itu `[KEPUTUSAN-100]`:

1. **Migrasi membuat partisi jauh ke depan**: migrasi awal database audit membuat partisi bulanan dari `2026-11` sampai `2029-12` untuk `audit_event` dan `audit_event_subject`. Tanggal mulai berupa literal tetap (bukan `now()`), sehingga migrasi deterministik di semua lingkungan.
2. **Job hanya memantau**: deployment `audit-verify` mengirim metrik jumlah partisi masa depan; peringatan bila kurang dari 6 bulan `[KEPUTUSAN-80]`. Tim lalu menulis migrasi lanjutan untuk 36 bulan berikutnya. Pemeriksaan "≥ 6 partisi masa depan" adalah **pemantauan production, bukan test `verify.sh`**: test yang bergantung pada tanggal hari ini akan merah sekitar pertengahan 2029 dan memblokir commit, sehingga T-18 hanya memeriksa struktur (review N09).
3. **Tanpa partisi `DEFAULT`**. Bila partisi bulan berjalan tidak ada, `INSERT` relay gagal, event tertahan di outbox tanpa hilang, dan peringatan jeda relay di atas 5 menit menyala `[DOK: ADR-009 butir 3]`. Partisi default ditolak karena menampung baris secara diam-diam dan menyulitkan penambahan partisi kemudian **(V8)**.
4. Batas bulan dalam **UTC**, sesuai penyimpanan `timestamptz` `[SRC-41]`.
5. Trigger penolak dibuat **di induk dan di setiap partisi**, karena statement yang langsung menyasar partisi tidak memicu trigger tingkat statement milik induk **(V8)**. Test T-18 memastikan setiap partisi punya kedua trigger dan semua index induk.

```sql
DO $$
DECLARE
  m date;
  p text;
BEGIN
  FOR m IN SELECT generate_series(date '2026-11-01', date '2029-12-01', interval '1 month')::date LOOP
    FOREACH p IN ARRAY ARRAY['audit_event', 'audit_event_subject'] LOOP
      EXECUTE format(
        'CREATE TABLE audit.%I PARTITION OF audit.%I FOR VALUES FROM (%L) TO (%L)',
        p || '_' || to_char(m, '"y"YYYY"m"MM'), p,
        to_char(m, 'YYYY-MM-DD') || ' 00:00:00+00',
        to_char(m + interval '1 month', 'YYYY-MM-DD') || ' 00:00:00+00');
      EXECUTE format('CREATE TRIGGER %I BEFORE UPDATE OR DELETE ON audit.%I FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification()',
        'tg_' || p || '_' || to_char(m, '"y"YYYY"m"MM') || '_reject_ud', p || '_' || to_char(m, '"y"YYYY"m"MM'));
      EXECUTE format('CREATE TRIGGER %I BEFORE TRUNCATE ON audit.%I FOR EACH STATEMENT EXECUTE FUNCTION util.fn_reject_modification()',
        'tg_' || p || '_' || to_char(m, '"y"YYYY"m"MM') || '_reject_truncate', p || '_' || to_char(m, '"y"YYYY"m"MM'));
    END LOOP;
  END LOOP;
END $$;
```
Nama trigger terpanjang `tg_audit_event_subject_y2029m12_reject_truncate` = 47 byte, di bawah batas §1.2.

Alternatif yang ditolak: fungsi `SECURITY DEFINER` milik pemilik yang dipanggil job untuk membuat partisi. Ditolak karena menambah kemampuan DDL di runtime di luar DD §0.6 B dan ADR-021.

Index BRIN untuk `recorded_at` tidak dipakai di rilis 1; tetap index B-tree DD B1. Kemampuan BRIN belum ber-SRC dan dievaluasi di Tahap 8 bila volume menuntut `[DOK: DD B1]`.

**Estimasi kasar volume audit (estimasi penyusun, bukan pengukuran)** (review N10). Asumsi: 30.000 pasien aktif bulanan (NFR-CAP-01 `[DOK: 03-prd.md]`) × sekitar 20 event per pasien per bulan, dikali 2 untuk event admin, sistem, integrasi, dan E-05, ≈ 1,2 juta event per bulan di audit Ruang Sehat. Dengan 0,5–2 KB per event termasuk sembilan index DD B1, itu ≈ 0,6–2,4 GB per bulan, atau ≈ 15–58 GB untuk jendela daring 24 bulan, belum termasuk audit RME, WAL, dan ruang kerja vacuum. Batas atasnya melebihi disk `db-audit` 60 GB `[KEPUTUSAN-78]` (§14 F-P13). Ambang peringatan disk `db-audit`: 70% (peringatan) dan 85% (kritis). Angka per event dan jumlah event per pasien diukur di uji beban NFR-CAP-04.

### 6.3 Akses sempit kepala rantai (temuan F-02)

`[KEPUTUSAN-102]` `[DOK: ADR-009 butir 4]`:
```sql
CREATE FUNCTION audit.fn_chain_head()
RETURNS TABLE (seq bigint, event_hash bytea, recorded_at timestamptz)
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, audit
AS $$
  SELECT e.seq, e.event_hash, e.recorded_at
    FROM audit.audit_event_key k
    JOIN audit.audit_event e ON e.event_id = k.event_id AND e.recorded_at = k.recorded_at
   ORDER BY k.seq DESC
   LIMIT 1
$$;
REVOKE ALL ON FUNCTION audit.fn_chain_head() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION audit.fn_chain_head() TO rs_audit_writer;
```
Pemilik fungsi adalah role pemilik skema audit. Di `rme_audit`, kebijakan `pol_audit_event_migration` (§5.6) memastikan fungsi tetap melihat semua baris.

### 6.4 Jalur tulis relay

`[KEPUTUSAN-102]` `[KEPUTUSAN-103]`:
1. Relay memegang **kunci advisory tingkat sesi** di database aplikasi (`pg_try_advisory_lock`), yang dilepas saat sesi berakhir `[SRC-234]` `[KEPUTUSAN-74]`. Kunci dipegang di **koneksi khusus di luar pool**, dan batch outbox dibaca serta dihapus **lewat koneksi yang sama**. Bila koneksi putus, kunci lepas dan batch yang sedang berjalan ikut gagal, sehingga dua relay tidak memproses bersamaan.
2. Per batch, di database audit dalam satu transaksi: panggil `audit.fn_chain_head()` (rantai kosong: `seq = 0`, `prev_hash` = 32 byte nol); untuk setiap event urut `created_at, id` dari outbox, buka SAVEPOINT (transaksi bersarang API sqlx, bukan literal SQL; aturan arch-check `tx-control`) lalu jalankan `INSERT INTO audit.audit_event_key (event_id, seq, recorded_at) VALUES (...)` **tanpa** `ON CONFLICT` dengan `seq = head + 1`. Galat `23505` dibedakan lewat **nama constraint** di galat database (`constraint_name`), bukan teks pesan `[KEPUTUSAN-284]`: `pk_audit_event_key` berarti kiriman ulang setelah relay gagal di tengah, sehingga relay menjalankan ROLLBACK TO SAVEPOINT dan event dilewati tanpa menaikkan `seq` `[DOK: DD B2]`; `23505` pada constraint lain (misalnya `uq_audit_event_key_seq`, butir 5) atau galat apa pun membatalkan **seluruh batch**. Bila `INSERT` berhasil, sisipkan `audit_event` dan `audit_event_subject` lalu RELEASE SAVEPOINT. Setelah semua event, commit. Hak `*_audit_writer` tetap `INSERT` saja (DD §0.6 B); `ON CONFLICT` dalam bentuk apa pun tidak dipakai, termasuk tanpa conflict target, karena semua bentuknya membutuhkan hak `SELECT` atas kolom yang dibaca `[SRC-470]` `[SRC-471]`. Rancangan versi 1.0 (`ON CONFLICT (event_id) DO NOTHING` + pemeriksaan jumlah baris, review N06 d) terbukti tidak dapat dijalankan dengan hak `INSERT` saja dan diganti `[KEPUTUSAN-284]`. Batas 64 event per batch menjaga jumlah subtransaksi per transaksi tetap kecil. Implementasi: `crates/audit-store/src/writer.rs` (F1-T24), dibuktikan `crates/audit/tests/relay_pg.rs` (kiriman ulang, konflik `seq`).
3. `recorded_at = greatest(now(), head.recorded_at)`. Dengan begitu `recorded_at` tidak pernah mundur terhadap `seq` walaupun jam server melangkah mundur, sehingga rentang `seq` per partisi tetap berurutan `[DOK: DD B]`. Selisih terhadap jam server tetap terpantau lewat `recorded_at − occurred_at` `[DOK: ADR-009 butir 6]`.
4. Setelah commit di database audit, hapus baris outbox yang terkirim di database aplikasi.
5. `UQ (seq)` di `audit_event_key` adalah pengaman terakhir: dua relay yang sempat berjalan bersamaan tidak dapat membuat cabang rantai, karena salah satunya gagal di constraint.

Registri kunci advisory (konstanta di crate `platform-jobs`, tidak pernah dipakai ulang) `[KEPUTUSAN-103]`:

| Kunci | Database | Pemegang |
| --- | --- | --- |
| 7001001 | `ruang_sehat` | `rs-backend audit-relay` |
| 7001002 | `ruang_sehat` | pengambil event Keycloak (di `rs-backend worker`) `[DOK: ADR-009 butir 2]` |
| 7001003 | `ruang_sehat_audit` | `rs-backend audit-verify` (verifikasi rantai dan ekspor arsip) |
| 7001004 | `ruang_sehat` | `rs-backend privacy-worker` |
| 7002001 | `rme` | `rme-backend audit-relay` |
| 7002002 | `rme` | dicadangkan untuk pengambil event Keycloak realm `rme` (padanan 7001002); pemegangnya ditetapkan Tahap 8 |
| 7002003 | `rme_audit` | `rme-backend audit-verify` |
| 7002004 | `rme` | `rme-backend privacy-worker` |

Kunci advisory **tingkat transaksi** (`pg_advisory_xact_lock(int4, int4)`, dilepas saat transaksi selesai) memakai ruang kunci dua-int4 yang terpisah dari kunci bigint di atas `[SRC-851]`. Kunci pertama = namespace `<kode modul><nomor kunci>`, kunci kedua = nilai per objek:

| Namespace | Modul | Kunci kedua | Dipakai |
| --- | --- | --- | --- |
| 101 | 01 identitas | 4 byte pertama SHA-256 dari `<realm>:<email ternormalisasi>` (tabrakan hanya membuat dua pendaftaran berjalan berurutan) | pendaftaran/undangan akun `pending_provisioning`: periksa email belum dipakai akun belum terhapus di realm itu lalu sisipkan akun (ADR-030 butir 5) `[KEPUTUSAN-305]` |
| 102 | 01 identitas | `1` (realm `korporat`), `2` (realm `pasien`, US-207 AC5) | batas harian reset faktor WhatsApp lapis IdP 5 per 24 jam **per realm** (sejak US-207 AC5 hitungan dan kunci dipisah per realm niat, sehingga reset pasien tidak menghabiskan kuota pemulihan HR): worker IdP mengambil kunci lalu menghitung niat `reset_wa_factor` `succeeded` 24 jam terakhir dan tiket penerimaan `idp_wa_reset_admission` yang belum `rejected`/`failed`, lalu (sakelar tulis hidup) menyisipkan tiket niat ini di transaksi yang sama, sebelum panggilan Keycloak (rancangan A32-T14 §3.2) `[KEPUTUSAN-1051]` `[KEPUTUSAN-1191]` |
| 1101 | 11 konten | nomor halaman tetap | penayangan halaman situs (US-1802 AC2) |
| 1501 | 15 privasi | 4 byte terakhir `patient.id` (bagian acak UUIDv7; tabrakan hanya membuat dua pasien berjalan berurutan) | persetujuan ulang pasien atas versi teks yang berlaku (`POST /patient/v1/consents`, US-104 AC4, TD-689): periksa butir yang sudah disetujui lalu sisipkan bukti baru, supaya permintaan paralel tidak menulis bukti ganda |
| 1901 | 19 korporat | `1` (satu kunci untuk realm `korporat`) | batas eksekusi pemulihan akses HR 5 per 24 jam: worker mengambil kunci lalu menghitung event `executed` 24 jam terakhir sebelum transisi (rancangan A32-T13 R2.8) `[KEPUTUSAN-969]` |

### 6.5 Detach dan arsip (ADR-009 butir 9)

Jendela daring awal 24 bulan; tidak ada pemusnahan sebelum PT-24 `[DOK: ADR-009 butir 9]`. Prosedur `[KEPUTUSAN-101]` `[KEPUTUSAN-157]`:

1. **Pemilihan**: partisi yang seluruh rentangnya lebih tua dari jendela daring.
2. **Verifikasi** oleh deployment `audit-verify` (§3.3): rantai sampai `seq` akhir partisi dihitung ulang dan dicocokkan dengan kepala rantai yang dibaca **langsung dari bucket WORM**; hasilnya ditulis ke `audit_chain_verification` dan harus `match` `[KEPUTUSAN-141]`.
3. **Ekspor** oleh deployment `audit-verify` dengan `*_audit_verifier_login` (hak baca seluruh rantai), bukan oleh relay (DBA5-B01): baris partisi `audit_event` urut `seq`, partisi `audit_event_subject` bulan yang sama, dan baris `audit_event_key` rentang itu, ke berkas JSON Lines; hitung SHA-256 berkas; unggah ke bucket NOS dengan Object Lock mode Compliance `[KEPUTUSAN-78]`; unduh ulang dan cocokkan hash. Hasilnya (bulan partisi, rentang `seq`, jumlah baris `audit_event` dan `audit_event_subject`, `boundary_event_hash`, kunci objek, SHA-256, waktu ekspor) diserahkan ke langkah 4.
4. **Detach + manifest** lewat **satu pemanggilan prosedur** `audit.pr_archive_detach(...)` yang kodenya ikut migrasi (keputusan orkestrator atas F-P07). Prosedur dimiliki pemilik skema audit dan `EXECUTE`-nya dicabut dari semua role, sehingga hanya pemilik yang dapat memanggilnya. Pemanggil: pemilik skema dengan kredensial dinamis OpenBao, lewat bastion dengan orang kedua, tercatat di log audit OpenBao `[KEPUTUSAN-81]` `[USER] T5-Q8`. Nilainya khusus production, sehingga pemanggilan ini **bukan berkas migrasi sqlx** (§11).
5. **Tabel yang sudah dilepas** berada di skema `audit_detached` tanpa hak untuk role mana pun selain pemilik, dan trigger penolaknya tetap ada **(V8: trigger ikut terbawa setelah detach)**.
6. **Penghapusan salinan daring** lewat prosedur `audit.pr_archive_drop_detached(...)`, hanya setelah uji pemulihan berkas arsip berhasil **dan** disetujui DBA + keamanan. Ini bukan pemusnahan arsip; arsip WORM tetap ada. DD B6 tidak punya kolom untuk mencatat penghapusan ini (tabel L tidak dapat di-update), sehingga pencatatannya ada di security log dan log audit OpenBao; kolom atau tabel pencatat di database dapat diusulkan lewat CR.
7. Baris `audit_event_key` untuk rentang yang diarsipkan tetap disimpan; pemangkasannya dievaluasi setelah PT-24 `[DOK: DD B2]`.

```sql
CREATE PROCEDURE audit.pr_archive_detach(
  p_manifest_id         uuid,          -- UUIDv7 dibuat alat pemanggil (ADR-002)
  p_partition_month     date,          -- bulan partisi, misalnya date '2025-03-01'
  p_from_seq            bigint,
  p_to_seq              bigint,
  p_row_count           bigint,        -- jumlah baris partisi audit_event
  p_subject_row_count   bigint,        -- jumlah baris partisi audit_event_subject
  p_boundary_event_hash bytea,
  p_archive_object_key  text,
  p_archive_sha256      bytea,
  p_exported_at         timestamptz)
LANGUAGE plpgsql
SET search_path = pg_catalog, audit
AS $$
DECLARE
  v_suffix text := to_char(p_partition_month, '"y"YYYY"m"MM');
  v_part   text := 'audit_event_' || v_suffix;
  v_end    timestamptz := (to_char(p_partition_month + interval '1 month', 'YYYY-MM-DD') || ' 00:00:00+00')::timestamptz;
  v_min bigint; v_max bigint; v_cnt bigint; v_sub_cnt bigint; v_hash bytea;
BEGIN
  SET LOCAL lock_timeout = '5s';
  IF p_partition_month IS DISTINCT FROM date_trunc('month', p_partition_month)::date THEN
    RAISE EXCEPTION 'archive_not_month_start: %', p_partition_month;
  END IF;
  IF v_end > now() - interval '24 months' THEN
    RAISE EXCEPTION 'archive_too_young: %', v_part;
  END IF;
  IF NOT EXISTS (SELECT 1 FROM audit.audit_chain_verification v
                  WHERE v.outcome = 'match' AND v.to_seq >= p_to_seq
                    AND v.finished_at = (SELECT max(finished_at) FROM audit.audit_chain_verification)) THEN
    RAISE EXCEPTION 'archive_chain_not_verified: %', v_part;
  END IF;
  EXECUTE format('SELECT min(seq), max(seq), count(*) FROM audit.%I', v_part) INTO v_min, v_max, v_cnt;
  IF v_min IS DISTINCT FROM p_from_seq OR v_max IS DISTINCT FROM p_to_seq OR v_cnt IS DISTINCT FROM p_row_count THEN
    RAISE EXCEPTION 'archive_mismatch: % (% % %)', v_part, v_min, v_max, v_cnt;
  END IF;
  EXECUTE format('SELECT count(*) FROM audit.%I', 'audit_event_subject_' || v_suffix) INTO v_sub_cnt;
  IF v_sub_cnt IS DISTINCT FROM p_subject_row_count THEN
    RAISE EXCEPTION 'archive_subject_mismatch: % (%)', v_suffix, v_sub_cnt;
  END IF;
  EXECUTE format('SELECT event_hash FROM audit.%I WHERE seq = $1', v_part) INTO v_hash USING p_to_seq;
  IF v_hash IS DISTINCT FROM p_boundary_event_hash THEN
    RAISE EXCEPTION 'archive_boundary_hash_mismatch: %', v_part;
  END IF;
  EXECUTE format('ALTER TABLE audit.audit_event DETACH PARTITION audit.%I', v_part);            -- [SRC-39], non-concurrent
  EXECUTE format('ALTER TABLE audit.audit_event_subject DETACH PARTITION audit.%I', 'audit_event_subject_' || v_suffix);
  INSERT INTO audit.audit_archive_manifest
    (id, created_at, partition_name, range_start, range_end, from_seq, to_seq, boundary_event_hash,
     archive_object_key, archive_sha256, exported_at, detached_at)
  VALUES (p_manifest_id, now(), v_part,
          (to_char(p_partition_month, 'YYYY-MM-DD') || ' 00:00:00+00')::timestamptz, v_end,
          p_from_seq, p_to_seq, p_boundary_event_hash, p_archive_object_key, p_archive_sha256, p_exported_at, now());
  EXECUTE format('ALTER TABLE audit.%I SET SCHEMA audit_detached', v_part);
  EXECUTE format('ALTER TABLE audit.%I SET SCHEMA audit_detached', 'audit_event_subject_' || v_suffix);
END;
$$;
REVOKE ALL ON PROCEDURE audit.pr_archive_detach(uuid, date, bigint, bigint, bigint, bigint, bytea, text, bytea, timestamptz) FROM PUBLIC;
```
- Batas 24 bulan ditulis sebagai konstanta di prosedur; perubahan jendela daring = migrasi baru yang mengganti prosedur.
- `DETACH PARTITION` dijalankan non-concurrent di dalam transaksi pemanggilan; perilaku `DETACH` dan `SET LOCAL` di dalam prosedur **(V8)**.
- `audit.pr_archive_drop_detached(p_partition_month date, p_restore_test_ref text)` dengan pola sama: memeriksa baris manifest ada, tabel berada di `audit_detached`, dan rujukan uji pemulihan tidak kosong, lalu `DROP TABLE` kedua partisi lepas.
- Pemeriksaan tambahan yang dievaluasi Tahap 8: *event trigger* yang menolak `DROP TRIGGER` dan `DISABLE TRIGGER` di skema `audit` (pembuatan event trigger memerlukan superuser **(V8)**) `[KEPUTUSAN-158]`.

---

## 7. Format ciphertext, blind index, dan DEK terbungkus

Dasar: enkripsi aplikasi dengan DEK per wadah dan KEK di luar database `[DOK: ADR-013 §3]`; aws-lc-rs 1.19.0 untuk AES-256-GCM, HMAC-SHA256, dan RNG `[SRC-173]` `[KEPUTUSAN-74]`; KEK di OpenBao Transit `[SRC-222]` `[KEPUTUSAN-79]`. Parameter AES-GCM (panjang nonce 12 byte dan tag 16 byte) dan batas pemakaian nonce acak per kunci adalah nilai standar algoritma yang **belum terdaftar SRC** (NIST SP 800-38D tidak ada di register) **(V8)**, dan API aws-lc-rs yang dipakai juga **(V8)**.

### 7.1 Amplop ciphertext versi 1

`[KEPUTUSAN-104]`

| Offset (byte) | Panjang | Isi |
| --- | --- | --- |
| 0 | 1 | Versi format = `0x01` (AES-256-GCM, nonce 12 byte, tag 16 byte, AAD v1) |
| 1 | 12 | Nonce acak dari RNG aws-lc-rs, baru untuk setiap enkripsi |
| 13 | *n* | Ciphertext (panjang = plaintext) |
| 13 + *n* | 16 | Tag autentikasi GCM |

Panjang kolom `bytea` = *n* + 29 byte. Plaintext kosong tetap 29 byte, sehingga CHECK minimal 29 byte dan byte pertama `0x01` (§4.1 butir 5) selalu terpenuhi oleh ciphertext yang sah. Versi baru (misalnya algoritma lain) memakai byte versi berbeda; CHECK format diperluas lewat migrasi *expand* sebelum versi baru ditulis.

**AAD (data terautentikasi tambahan) v1**, disusun berurutan, setiap bidang didahului panjang 2 byte *big-endian*:

| # | Bidang | Isi |
| --- | --- | --- |
| 1 | Label AAD | ASCII `rs.aad.v1` |
| 2 | Konteks enkripsi | Pengenal logis kolom dari registri di crate `crypto`, misalnya `chat_message.body_enc`. Bukan nama fisik dari katalog, sehingga penggantian nama tabel dengan *expand/contract* tidak merusak dekripsi |
| 3 | Sistem | ASCII `rs` atau `rme` |
| 4 | ID baris | 16 byte UUID baris pemilik kolom (diketahui sebelum `INSERT` karena UUIDv7 dibuat aplikasi, ADR-002) |
| 5 | `data_key_id` | 16 byte UUID DEK yang dipakai |

Akibatnya ciphertext yang dipindah ke baris, kolom, sistem, atau DEK lain gagal didekripsi (tag tidak cocok). Ini melengkapi FK komposit wadah DD §0.2 terhadap penyerang yang punya akses tulis database. Pemeriksaan `container_type` tetap di pustaka `[DOK: DD §0.2]`. Kolom yang diperbarui di tempat (misalnya `client_secret_enc` saat rotasi) dienkripsi ulang dengan nonce baru dan ID baris yang sama.

Contoh ukuran: NIK 16 digit ASCII → 45 byte; kode verifikasi resep → panjang kode + 29 byte. Batas panjang teks bebas (chat, tiket) ditetapkan validasi API sebelum enkripsi `[DOK: DD §0.2]`; batas ukuran `bytea` di PostgreSQL **(V8)**.

Satu DEK per wadah membuat jumlah enkripsi per kunci kecil (misalnya pesan chat satu sesi), jauh di bawah batas yang biasa disarankan untuk nonce acak 96 bit **(V8)**.

### 7.2 Blind index

`[KEPUTUSAN-105]` `[DOK: ADR-013 §4]` `[SRC-46]`:
- `nik_bidx = HMAC-SHA256(K_nik[v], "rs.nik.v1" ‖ 0x00 ‖ NIK_normal)`, disimpan **utuh 32 byte**; `NIK_normal` = 16 digit ASCII setelah membuang spasi dan tanda baca dan lolos validasi 16 digit `[DOK: ADR-013 §4]`. CHECK `ck_<tabel>_nik_bidx CHECK (octet_length(nik_bidx) = 32)` dan `ck_<tabel>_nik_bidx_key_version CHECK (nik_bidx_key_version >= 1)`.
- Kode verifikasi resep: `verification_code_bidx = HMAC-SHA256(K_rx[v], "rs.rxcode.v1" ‖ 0x00 ‖ kode_normal)` `[DOK: DD A9.8]`.
- **Kunci terpisah per tujuan dan per sistem**: `K_nik` Ruang Sehat, `K_rx` Ruang Sehat, `K_nik` RME (pasien dan tenaga kesehatan fasyankes). Blind index NIK tidak pernah dicocokkan lintas sistem, sehingga bocornya kunci satu sistem tidak membuka sistem lain.
- Kunci disimpan di OpenBao KV `[KEPUTUSAN-79]` sebagai peta `{versi: kunci}` dengan nomor versi eksplisit di isi rahasia, tidak bergantung pada fitur versi bawaan KV **(V8)**. Kolom `*_key_version` = nomor versi itu `[DOK: DD §0.2]`. Panjang kunci 32 byte acak.
- NIK staf Verifikator (`app.account.staff_nik_bidx` + `staff_nik_bidx_key_version`, `[KEPUTUSAN-294]`, US-201 AC8): rumus dan kunci `K_nik` Ruang Sehat yang sama, CHECK 32 byte dan versi ≥ 1 (diperiksa generik T-20), **tanpa** `nik_enc`. Pencocokan dengan NIK pemilik akun lintas versi kunci: NIK pemilik akun didekripsi lalu dihitung ulang dengan versi kunci staf. Akibatnya kolom ini tidak ikut ditulis ulang saat rotasi; versi kunci yang masih dirujuk `staff_nik_bidx_key_version` tidak boleh dibuang dari peta kunci sampai NIK staf dimasukkan ulang `[DOK: DD A1.1]`.
- Rotasi kunci NIK mengikuti prosedur DD A2.8 (tulis ulang ketiga tabel dalam satu transaksi per akun) `[DOK: DD A2.8]`. Kode verifikasi resep yang sudah tercetak tetap dicari dengan versi kuncinya `[DOK: DD A9.8]`.

### 7.3 DEK terbungkus dari OpenBao Transit

`[KEPUTUSAN-106]`:
- Satu kunci Transit per sistem (`rs-dek-kek`, `rme-dek-kek`) berjenis AES-256 GCM (nama tipe kunci Transit **(V8)**). Hak `datakey` dan `decrypt` hanya untuk identitas proses yang membutuhkan; `rewrap` hanya untuk prosedur rotasi `[KEPUTUSAN-79]`.
- Pengecualian (CR-048 B48-T5, `[KEPUTUSAN-1351]`, menunggu review keamanan gate TD-461): kunci Transit turunan `idp-phone` (AES-256 GCM, `derived=true`, context = ID niat) untuk enkripsi langsung nomor WhatsApp di `app.idp_phone_pending` (A1.9), tanpa DEK. Api hanya `encrypt`, worker hanya `decrypt` `[SRC-485]`.
- DEK baru: 256 bit dari endpoint `datakey` Transit, yang mengembalikan kunci acak yang terbungkus kunci bernama `[SRC-222]`; varian yang juga mengembalikan plaintext dipakai saat wadah dibuat **(V8: nama endpoint dan bentuk respons)**. Plaintext DEK hanya di memori proses, di-cache dengan batas waktu `[DOK: ADR-013 konsekuensi]` `[KEPUTUSAN-79]`.
- `data_key.wrapped_dek` menyimpan ciphertext Transit **apa adanya sebagai byte UTF-8** (opaque); aplikasi tidak mengurai isinya. Format string ciphertext Transit **(V8)**.
- `data_key.kek_ref` = `openbao-transit:<mount>:<nama kunci>:v<versi>`. Versi diambil dari respons Transit bila tersedia **(V8)**; bila tidak, cukup `<mount>:<nama kunci>` dan versi dibaca dari awalan ciphertext setelah formatnya terverifikasi.
- Rotasi KEK: `rotate` di Transit; DEK lama tetap terbuka selama versinya ≥ `min_decryption_version` `[SRC-222]`. Bila `min_decryption_version` hendak dinaikkan, baris dengan versi lama dibungkus ulang lewat `rewrap` oleh prosedur dua orang yang memakai kredensial dinamis `*_key_rotation` (§3.4, §4.10) dan dicatat di security log `[DOK: DD A19.7]`.

---

## 8. Nomor yang dibaca manusia

Dasar: `text` unik, format ditetapkan Tahap 5 `[KEPUTUSAN-57]` `[DOK: DD §0.2]`. Kebutuhan: dapat diketik dan dibacakan; tidak membocorkan volume transaksi; sulit ditebak (nomor resep dipasangkan dengan kode verifikasi di halaman publik, RX-01 `[DOK: ADR-012 butir 3]`; kode check-in dapat diketik petugas fasyankes, US-1304 AC2 `[DOK: 03-prd.md]`).

`[KEPUTUSAN-107]`:

| Kolom | Format | Contoh | Ruang acak |
| --- | --- | --- | --- |
| `patient_order.order_number` | `RS-YYMMDD-XXXXXX` | `RS-270301-7K3QXP` | 32⁶ ≈ 1,07 × 10⁹ per hari |
| `prescription.prescription_number` | `RX-YYMMDD-XXXXXX` | `RX-270301-M4D9TZ` | sama |
| `complaint_ticket.ticket_number` | `TK-YYMMDD-XXXXXX` | `TK-270301-2HQ8WN` | sama |
| `data_subject_request.request_number` | `DS-YYMMDD-XXXXXX` | `DS-270301-B7R1KC` | sama |
| `b2b_invoice.invoice_number` | `IV-YYMMDD-XXXXXX` | `IV-270301-01Z0ZJ` | sama; tanggal = tanggal terbit WIB (CR-047 Paket 5a, `[KEPUTUSAN-1320]`) |
| `b2b_payment_attempt.gateway_order_ref` (rancangan CR-057, §16) | `KP-YYMMDD-XXXXXX` | `KP-270301-5M8RTQ` | sama; dikirim sebagai `order.invoice_number` DOKU (16 karakter, di bawah batas 30 bila kanal kartu aktif `[SRC-1124]`); awalan `KP-` dipakai job notifikasi untuk memilah pembayaran korporat (ADR-036 butir 6, 7) |
| `corporate_order_number.order_number` (TD-573, §22.1) | `PK-YYMMDD-XXXXXX` | `PK-261220-7K3QXP` | sama; tanggal = tanggal WIB `created_at` (CHECK `ck_co_number_date`) `[KEPUTUSAN-1883]`; awalan berbeda dari `KP-` dan `IV-` |
| `appointment.check_in_code` | `XXXXXXXX` (8 karakter, tanpa tanggal; ditampilkan `XXXX-XXXX`) | `7K3Q-XP2M` | 32⁸ ≈ 1,1 × 10¹² |

Ketentuan:
- **Alfabet 32 karakter**: `0123456789ABCDEFGHJKMNPQRSTVWXYZ` (tanpa I, L, O, U supaya tidak tertukar dengan 1 dan 0). Masukan manual dinormalisasi: huruf besar, buang `-` dan spasi, `O`→`0`, `I`/`L`→`1`.
- **Bagian acak dari RNG aws-lc-rs** `[SRC-173]`, dibangkitkan di aplikasi. Sequence database ditolak karena membocorkan volume dan dapat ditebak berurutan.
- `YYMMDD` = tanggal WIB saat entitas dibuat, mengikuti tampilan backoffice WIB `[DOK: ADR-017]` (AB-42). Tanggal pesanan bukan rahasia bagi pemegang nomornya.
- **Keunikan** dijaga `UQ` yang sudah ada di DD `[DOK: DD A8.1, A9.8, A10.1, A16.1, A17.1]`. Bila `INSERT` gagal karena pelanggaran unik pada kolom nomor, aplikasi membangkitkan ulang, paling banyak 5 kali. Perkiraan bentrokan untuk 10.000 pesanan per hari ≈ 10.000² / (2 × 32⁶) ≈ 0,05 kejadian per hari (estimasi penyusun), cukup ditangani pengulangan.
- CHECK format (sintaks ekspresi reguler PostgreSQL **(V8)**):
  ```sql
  CONSTRAINT ck_patient_order_order_number CHECK (order_number ~ '^RS-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$')
  CONSTRAINT ck_appointment_check_in_code CHECK (check_in_code ~ '^[0-9A-HJKMNP-TV-Z]{8}$')
  ```
- Format nomor resep dapat berubah bila regulasi resep elektronik menetapkan format lain `[TIDAK DIKETAHUI]` (L-05, US-309 AC5) `[DOK: DD A9.8]`; perubahan = CHECK baru lewat *expand/contract*.
- Di RME, `rme_visit.check_in_code` menyimpan kode dari Ruang Sehat apa adanya dengan keunikan per fasyankes `[DOK: DD C3.2]`; CHECK format yang sama ditambahkan supaya kode yang rusak dari integrasi ditolak.

---

## 9. Antrean job, outbox, dan index tambahan

### 9.1 Tabel antrean job (butir 10)

Tabel antrean sudah ada di DD: `job` `[DOK: DD A19.4]` dan `rme_job` `[DOK: DD C6.7]`, diambil dengan `SELECT ... FOR UPDATE SKIP LOCKED` `[SRC-36]` `[DOK: ADR-007 butir 3]`. Tidak ada tabel baru. Mekanisme penguncian job tunggal ditetapkan di KEPUTUSAN-74 (`pg_try_advisory_lock` tingkat sesi `[SRC-234]`) dan registrinya di §6.4.

Pola pengambilan dengan sewa `[KEPUTUSAN-108]`:
```sql
WITH next AS (
  SELECT id FROM app.job
   WHERE status = 'queued' AND run_at <= now()
   ORDER BY run_at
   LIMIT $1
   FOR UPDATE SKIP LOCKED
)
UPDATE app.job j
   SET status = 'running', locked_by = $2, locked_until = now() + $3::interval,
       attempt_count = j.attempt_count + 1
  FROM next
 WHERE j.id = next.id
RETURNING j.id, j.job_type, j.payload, j.attempt_count, j.max_attempts;
```
- Transaksi pengambilan di-commit segera; job dikerjakan di transaksi tersendiri, lalu `status` menjadi `succeeded`, atau kembali `queued` dengan `run_at` mundur bertahap, atau `failed` bila `attempt_count >= max_attempts`. Job idempoten `[DOK: ADR-007 konsekuensi]`.
- **Penyelesaian dipagari sewa** (review N06 a): `UPDATE app.job SET status = 'succeeded', finished_at = now() WHERE id = $1 AND status = 'running' AND locked_by = $2`. Nol baris berarti sewa sudah diambil alih pekerja lain; hasil pekerja lama dibuang (aman karena job idempoten).
- **Penyapu** periodik (review N06 b): job `running` yang `locked_until < now()` (pekerja mati) dikembalikan ke `queued` bila `attempt_count < max_attempts`, atau menjadi `failed` bila sudah mencapai batas, sehingga job yang selalu membuat pekerja mati tidak berulang tanpa akhir.
- **RME**: `rme_worker` mengambil dari `rme_job` dengan kebijakan antrean lintas tenant, lalu memasang `set_config('rme.fasyankes_id', <fasyankes_id job>, true)` di transaksi pengerjaan `[DOK: DD §0.6 C]` `[KEPUTUSAN-55]`. Job tanpa tenant (pemuatan terminologi) tidak memasang konteks dan hanya menyentuh `terminology_code`.

Outbox (`integration_outbox`, `notification_outbox`, `rme_integration_outbox`) tidak punya status `running` `[DOK: DD A19.2, A19.3]`, sehingga **sewa outbox = memajukan `available_at`** (review N06 c): transaksi pengambilan memilih baris `status = 'pending' AND available_at <= now()` dengan `FOR UPDATE SKIP LOCKED`, lalu mengisi `available_at = now() + <masa sewa>` dan menaikkan `attempt_count`. Pengirim yang mati membuat baris muncul kembali setelah masa sewa; keberhasilan mengubah `status` menjadi `delivered`/`done` dengan pagar `attempt_count` yang sama. Outbox audit dibaca relay urut `created_at, id` **tanpa kursor**: baris yang terkirim dihapus, sehingga transaksi yang commit terlambat dengan `created_at` lebih awal tetap terambil di batch berikutnya, tidak terlewat `[KEPUTUSAN-108]`.

### 9.2 Index yang tidak ditambah

- Proyeksi status: index DD (`ix (status, updated_at)` dan partial index status belum akhir) sudah mencakup jaring pengaman harian `[DOK: DD A8.3, §D.7]`.
- Pencarian katalog `pg_trgm`: index trigram partial sudah ada di DD `[DOK: DD §0.2]`.
- `integration_outbox` dan `notification_outbox`: `ix (status, available_at)` DD cukup, karena baris selesai dihapus `[DOK: DD A19.2, A19.3]`.

### 9.3 Index tambahan (usulan, divalidasi uji beban NFR-CAP-04)

`[KEPUTUSAN-109]`

| Index usulan | Alasan |
| --- | --- |
| `ix_job_locked_until_running ON app.job (locked_until) WHERE status = 'running'` dan padanannya di `rme_job` | Penyapu sewa kedaluwarsa (§9.1) |
| `ix_upload_slot_expires_at ON app.upload_slot (expires_at)` dan `ix_rme_upload_slot_expires_at` | Pembersihan DD §D.2 menyebut tabel ini, tetapi DD A19.5 belum punya index `expires_at` |
| `ix_rme_inbound_event_expires_at ON app.rme_inbound_event (expires_at)` | Sama, DD C6.8 |
| `ix_audit_outbox_created_at_id ON app.audit_outbox (created_at, id)` menggantikan `ix (created_at)` DD; padanan di `rme_audit_outbox` | Urutan baca relay yang deterministik |

`external_access_token` tidak diberi index `expires_at`, karena barisnya paling banyak dua per fasyankes (`UQ (fasyankes_id, target)`) `[DOK: DD C1.5]`.

---

## 10. Pengaturan server dan koneksi

Semua nilai di bagian ini adalah **nilai awal penyusun** `[KEPUTUSAN-139]`, divalidasi uji beban NFR-CAP-04 di staging yang dinaikkan ke ukuran production `[KEPUTUSAN-78]`. Nama parameter server dan opsi pool sqlx **(V8)**.

### 10.1 Server (per instans)

| Pengaturan | (a) `db-app` 8 vCPU/16 GB | (b) `db-audit` 2 vCPU/4 GB | (c) `db-rme` 4 vCPU/4 GB | Dasar |
| --- | --- | --- | --- | --- |
| `max_connections` | 200 | 80 | 120 | Jumlah pool §10.3 + cadangan admin |
| `shared_buffers` | 4 GB | 1 GB | 1 GB | Estimasi penyusun ±25% RAM **(V8: panduan dokumentasi)** |
| `TimeZone` (server dan `ALTER DATABASE`) | `UTC` | `UTC` | `UTC` | Server aplikasi UTC `[DOK: ADR-017 butir 1]`; `timestamptz` tersimpan UTC `[SRC-41]` |
| TLS | `ssl = on`, versi minimum TLS 1.3 | sama | sama | Semua lalu lintas internal TLS `[DOK: ADR-013 butir 1]`; kedua ujung milik kita sehingga TLS 1.2 tidak perlu |
| Autentikasi | `pg_hba`: hanya `hostssl` dengan `scram-sha-256`, per database dan per grup, dari subnet privat dan jaringan WireGuard; selain itu `reject` | sama | sama | `[KEPUTUSAN-78]` (firewall privat) |
| `archive_mode`, `archive_timeout` | aktif, 60 detik, `archive_command` pgBackRest | sama | sama | `archive_timeout` sekitar satu menit `[SRC-38]`; pgBackRest `[SRC-235]` `[KEPUTUSAN-78]` |
| Log | `log_connections`, `log_disconnections` aktif; `log_statement = none`; `log_min_duration_statement = 1s`; nilai parameter tidak dicatat (panjang log parameter = 0, juga saat galat); untuk `openbao_*_admin` pengaturan per role §3.4 supaya teks `CREATE ROLE ... PASSWORD` tidak tercatat | sama | sama | Log PostgreSQL masuk security/application log tanpa data pribadi dan tanpa rahasia `[DOK: ADR-010]` `[DOK: ADR-005]` |
| Disk | Peringatan 70%, kritis 85% | sama; lihat estimasi volume audit §6.2 | sama | `[KEPUTUSAN-80]` |
| `log_line_prefix` | memuat waktu, PID, `user`, `database`, `application_name` | sama | sama | Atribusi per role login (§3.1) |

Standby streaming di Hostinger, role replikasi, dan role koneksi pgBackRest ditetapkan Tahap 8 Fase 1 **(V8)**; replikasi berjalan lewat WireGuard + TLS `[KEPUTUSAN-78]`. Tanpa PgBouncer di rilis 1: jumlah koneksi kecil, dan kunci advisory tingkat sesi tidak cocok dengan pooling per transaksi `[KEPUTUSAN-139]`.

### 10.2 Batas waktu per role login (`ALTER ROLE ... IN DATABASE ... SET`)

| Role login | `statement_timeout` | `lock_timeout` | `idle_in_transaction_session_timeout` | Alasan |
| --- | --- | --- | --- | --- |
| `rs_api`, `rs_realtime`, `rme_api`, `rme_api_auth`, `rme_api_operator` | 3 s | 2 s | 30 s | p95 baca 500 ms, tulis 1 s (NFR-PERF-01/02 `[DOK: 03-prd.md]`); di atas 3 s permintaan sudah gagal secara layanan |
| `rs_worker`, `rme_worker_login` | 60 s | 5 s | 60 s | Job batch |
| `rs_privacy_worker_login`, `rme_privacy_worker_login` | 300 s | 5 s | 60 s | Retensi dan anonimisasi per batch |
| `*_audit_relay_login`, `*_audit_writer_login` | 30 s | 5 s | 30 s | Batch relay |
| `rs_audit_reader_login`, `rme_audit_tenant_reader_login` | 30 s | 2 s | 30 s | Halaman Audit Log; export Auditor di job tersendiri |
| `*_audit_verifier_login` | 0 (tanpa batas) | 5 s | 60 s | Verifikasi seluruh rantai harian dan ekspor arsip (`audit-verify`) |
| Pemilik skema (migrasi, dinamis) | 15 min (dipasang di penjaga migrasi §11.2, karena role dinamis tidak dapat diberi `ALTER ROLE ... SET` di bootstrap) | 5 s | 60 s (pengaturan database) | Migrasi gagal cepat daripada mengantre di belakang kunci tabel |
| `keycloak` | bawaan | bawaan | 60 s | Dikelola Keycloak |

### 10.3 Pool sqlx per proses

| Proses | Role login | Instans | Pool maks per instans | Total |
| --- | --- | --- | --- | --- |
| api | `rs_api` | 2 | 20 | 40 |
| realtime | `rs_realtime` | 2 | 10 | 20 |
| worker | `rs_worker` | 2 | 10 | 20 |
| `privacy-worker` (1 aktif) | `rs_privacy_worker_login` | 2 | 4 (1 koneksi khusus kunci 7001004 + 3) | 8 |
| `audit-relay` (1 aktif) | `rs_audit_relay_login` | 2 | 3 (1 koneksi khusus kunci 7001001 + 2) | 6 |
| Keycloak | `keycloak` | 2 | 20 (opsi pool Keycloak **(V8)**) | 40 |
| agen metrik | `rs_metrics` | 1 | 2 | 2 |
| **Total (a)** | | | | **136** |
| `rme-backend api` | `rme_api` / `rme_api_auth` / `rme_api_operator` | 2 | 15 / 3 / 2 | 40 |
| `rme-backend worker` | `rme_worker_login` | 2 | 8 | 16 |
| `rme-backend audit-relay` | `rme_audit_relay_login` | 2 | 3 | 6 |
| `rme-backend privacy-worker` | `rme_privacy_worker_login` | 2 | 3 | 6 |
| agen metrik | `rme_metrics` | 1 | 2 | 2 |
| **Total (c)** | | | | **70** |
| Instans (b): `*_audit_writer_login` (relay, 2 × 3 per sistem = 12), `rs_audit_reader_login` (api, 2 × 5 = 10), `rme_audit_tenant_reader_login` (rme api, 2 × 3 = 6), `*_audit_verifier_login` (`audit-verify`, 2 × 2 per sistem = 8), agen metrik 2 | | | | **38** |

Deployment `audit-relay`, `audit-verify`, dan `privacy-worker` berjalan dua instans (app-1 dan app-2) supaya ada pengganti, tetapi hanya satu yang aktif lewat kunci advisory (§6.4); instans siaga hanya memegang koneksi kunci yang mencoba ulang berkala.

Ketentuan koneksi `[KEPUTUSAN-139]`:
- URL koneksi memakai `sslmode=verify-full` dengan sertifikat CA internal; perangkat CA internal ditetapkan Tahap 8 Fase 1 **(V8)**.
- `application_name` = nama proses dan versi.
- Pool: `min_connections` 2, `acquire_timeout` 3 s untuk api (5 s lainnya), `idle_timeout` 10 menit, `max_lifetime` 30 menit, sehingga password yang dirotasi berlaku tanpa restart penuh.
- Saat koneksi dibuka, aplikasi memeriksa `current_setting('TimeZone') = 'UTC'` dan `current_user` sesuai harapan, lalu menolak start bila berbeda. Tidak ada pengaturan sesi lain yang dipasang di tingkat koneksi; konteks tenant RME hanya per transaksi (§5.1).
- Batas waktu operasi sqlx di sisi klien dibuat sedikit di atas `statement_timeout` role, sehingga galat yang terlihat berasal dari server dengan kode yang jelas.

---

## 11. Aturan migrasi

### 11.1 Alat dan direktori

- **sqlx-cli 0.9.1** `[SRC-182]`, SQL murni, maju saja (*forward-only*), pola *expand/contract* `[KEPUTUSAN-74]` `[DOK: ADR-019]`. Perintah dan opsi CLI (misalnya sumber direktori dan URL database) **(V8)**.
- **Satu direktori per skema database** `[KEPUTUSAN-89]`: `db/migrations/app/` → `ruang_sehat`; `db/migrations/rme/` → `rme`; `db/migrations/audit/` → **kedua** database audit (skema sama, DD B). Perbedaan antar-database audit (awalan nama role, RLS tenant hanya di `rme_audit`) ditangani di SQL lewat fungsi pemetaan `util.fn_audit_role(<nama logis>)` yang mengembalikan `rs_<nama>` atau `rme_<nama>` berdasarkan `current_database()`, dan blok RLS yang hanya berjalan bila `current_database() = 'rme_audit'` `[KEPUTUSAN-140]`. Satu sumber mencegah kedua skema audit menyimpang; test menjalankan direktori ini ke kedua database dan memeriksa hak masing-masing.
- Nama berkas: awalan versi sqlx + deskripsi snake_case `[DOK: ADR-001]` (bentuk awalan **(V8)**).
- Berkas yang sudah diterapkan di lingkungan mana pun **tidak pernah diubah**; koreksi = berkas baru. Pemeriksaan checksum sqlx **(V8)**.
- Setiap perubahan skema diikuti `cargo sqlx prepare` dan metadata `.sqlx` di-commit; CI menjalankan `cargo sqlx prepare --check` `[SRC-166]` `[KEPUTUSAN-74]`.
- **`verify.sh` meniru jalur production** (review N01): superuser testcontainer menjalankan `db/roles/` (§3.5), lalu membuat role login sementara dengan pernyataan yang sama seperti `creation_statements` OpenBao (§3.4), dan migrasi dijalankan dengan role itu, bukan dengan superuser. Dengan begitu kesalahan `search_path`, kepemilikan, dan penjaga `current_user` tertangkap sebelum staging.

### 11.2 Penjaga di awal setiap berkas

`[KEPUTUSAN-140]`:
```sql
DO $$
BEGIN
  IF current_user <> 'rs_migration' THEN
    RAISE EXCEPTION 'migration must run as rs_migration, got % (session %)', current_user, session_user;
  END IF;
END $$;
SET LOCAL lock_timeout = '5s';
SET LOCAL statement_timeout = '15min';
```
`SET LOCAL` bergantung pada sqlx menjalankan setiap berkas dalam transaksi **(V8)**. Direktori `audit/` memeriksa `current_user` terhadap `util.fn_audit_role('audit_migration')`.

### 11.3 Expand/contract dan migrasi data

- Deploy bergulir menjalankan versi N dan N+1 bersamaan; migrasi diterapkan **sebelum** deploy, dan setiap migrasi harus kompatibel dengan kode versi sebelumnya `[DOK: ADR-019]`. Urutan: *expand* (tambah kolom/tabel/index, kolom baru boleh `NULL` atau bernilai bawaan konstan) → deploy kode yang menulis keduanya → migrasi data → deploy kode yang hanya membaca bentuk baru → *contract* (hapus yang lama) di rilis berikutnya.
- **Migrasi data terpisah dari migrasi skema**: satu berkas hanya berisi DDL atau hanya DML. Migrasi data idempoten. Pengisian ulang tabel besar dikerjakan sebagai job bertahap (§9.1), bukan dalam satu migrasi.
- Index pada tabel yang sudah besar dibuat dengan `CREATE INDEX CONCURRENTLY`, yang tidak dapat berjalan di dalam transaksi **(V8)**; dukungan sqlx untuk berkas tanpa transaksi **(V8)**. Sampai keduanya terverifikasi, index baru pada tabel besar dibuat di jendela pemeliharaan NFR-AVL-03 `[DOK: 03-prd.md]`. Saat go-live semua tabel masih kecil.
- `NOT NULL` baru pada tabel besar: tambah sebagai CHECK `NOT VALID`, validasi terpisah, baru ubah ke `NOT NULL` **(V8)**.
- **Tingkat kunci pola expand** (dokumentasi PostgreSQL 18 `ALTER TABLE`, usulan SRC baru TD-1109): `ADD COLUMN` dan `ADD CONSTRAINT ... CHECK ... NOT VALID` mengambil `ACCESS EXCLUSIVE` (sesaat, tanpa memindai tabel); `ADD FOREIGN KEY ... NOT VALID` mengambil `SHARE ROW EXCLUSIVE` pada tabel perujuk dan tabel rujukan; `VALIDATE CONSTRAINT` mengambil `SHARE UPDATE EXCLUSIVE` pada tabel yang diubah (ditambah `ROW SHARE` pada tabel rujukan untuk FK). Karena itu setiap berkas memasang `lock_timeout` (§11.2). Komentar header migrasi `20261223990000_lab_result.sql` yang hanya menyebut `SHARE UPDATE EXCLUSIVE` untuk langkah `upload_slot` kurang lengkap; berkas itu sudah di-commit dan tidak diubah (maju saja, ADR-019), koreksinya dicatat di sini dan di DD A19.5.

### 11.4 Tabel immutable dan migrasi

- Tabel T, R, dan L **tidak dapat di-backfill** karena trigger penolak berlaku juga bagi pemilik (§4.5). Kolom baru di tabel ini harus `NULL` atau bernilai bawaan konstan, dan nilai lama dibiarkan `NULL` `[DOK: ADR-004]`.
- **Tanpa pengecualian** (DBA5-B02). Koreksi data di tabel T dan R hanya lewat baris pembalik (*reversal entry*) atau versi baru `[DOK: ADR-004]` `[DOK: ADR-008]`. Baris tabel L hanya dihapus pekerja privasi setelah masa retensi habis (§4.2 (2)) `[DOK: ADR-008]` `[DOK: ADR-013 §5]`. Jalur `ALTER TABLE ... DISABLE TRIGGER` diikuti `UPDATE`/`DELETE` bertentangan dengan ADR-004, yang menolak "update langsung dengan audit log". Bila kelak ada kebutuhan koreksi fisik (misalnya putusan legal L-06), itu diajukan sebagai change request atas ADR-004/ADR-008, bukan dilakukan lewat migrasi `[KEPUTUSAN-140]`.
- **Pemeriksaan teks di `verify.sh`** (langkah migrasi, `[KEPUTUSAN-82]`) menolak berkas di `db/migrations/` yang memuat `DISABLE TRIGGER` atau `DROP TRIGGER` dengan nama trigger berpola `tg_*_reject_*`, `tg_*_guard_delete`, `tg_*_one_way`, `tg_*_effective_lock`, `tg_*_no_backdate`, `tg_*_published_lock`, atau `tg_*_single_source` (tidak peka huruf besar-kecil). Pemeriksaan katalog T-08 juga memastikan trigger itu tetap ada dan aktif setelah semua migrasi diterapkan `[KEPUTUSAN-158]`.

Penggantian trigger yang sah (misalnya memperbaiki fungsi penolak) dilakukan dengan `CREATE OR REPLACE FUNCTION` atas fungsi di `util`, tanpa melepas trigger; berkas semacam ini termasuk migrasi "trigger penolak" yang wajib direview DBA + keamanan (§11.5).

### 11.5 Review dan bukti

- Migrasi yang menyentuh database audit, role, grant, trigger penolak, atau kebijakan RLS wajib direview DBA dan keamanan `[DOK: ADR-021 butir 4]` `[KEPUTUSAN-81]`. Semua migrasi termasuk modul kritis T1 "file migrasi skema dan hak role database" `[DOK: CLAUDE.md]`.
- `verify.sh` langkah 2 menerapkan semua migrasi ke PostgreSQL 18 kosong (testcontainers) untuk `ruang_sehat`, `ruang_sehat_audit`, `rme_audit`, dan `rme`, lalu menjalankan test katalog §12 dan test RLS §5.5 `[KEPUTUSAN-82]`.
- Production: skrip deploy di bastion menjalankan migrasi dengan kredensial pemilik dinamis sebelum deploy bergulir `[KEPUTUSAN-81]` `[USER] T5-Q8`.

---

## 12. Test katalog wajib (`verify.sh` langkah 2)

Ditambah test RLS T-10–T-17 (§5.5). Semua dijalankan dengan role sungguhan, bukan superuser.

| ID | Pemeriksaan | Dasar |
| --- | --- | --- |
| T-01 | Nama objek: prefiks §1.1, panjang ≤ 60 byte, snake_case | `[KEPUTUSAN-90]`, `[DOK: ADR-001]` |
| T-02 | Tidak ada objek di luar skema terdaftar (§2.1); skema `public` tidak ada; tabel catatan migrasi sqlx berada di `app` atau `audit` | `[KEPUTUSAN-91]` |
| T-03 | `PUBLIC` tidak punya `CONNECT`/`TEMP` di database proyek dan tidak punya `EXECUTE` atas fungsi dan prosedur proyek (`pr_archive_*` hanya pemilik) | `[KEPUTUSAN-91]`, `[KEPUTUSAN-157]` |
| T-04 | Semua tabel, fungsi, prosedur, dan tabel catatan migrasi dimiliki role pemilik skema, setelah migrasi dijalankan dengan role dinamis tiruan (§11.1) | `[KEPUTUSAN-97]` |
| T-05 | Atribut role (§3.1): tanpa `SUPERUSER`/`BYPASSRLS`; `CREATEROLE` hanya `openbao_*_admin`; grup `NOLOGIN`; keanggotaan yang saling meniadakan tidak ada; tidak ada role login tanpa proses pemegang (misalnya `rme_audit_reader_login` tidak ada) | `[DOK: ADR-012 butir 8]` |
| T-06 | Setiap tabel punya komentar `class:`; hak tabel per grup sama persis dengan aturan kelas DD §0.6 (tidak kurang, tidak lebih) | `[KEPUTUSAN-94]` |
| T-07 | Hak `UPDATE` per kolom `*_privacy_worker` = kolom bertanda `anonymize` + `anonymized_at`, `updated_at`, `updated_by` (+ kolom soft delete untuk `account_owner_nik_registry`) | `[DOK: DD §0.2, §0.6]` |
| T-08 | Trigger sesuai §4.11 untuk setiap kelas, ada dan aktif; setiap tabel L punya argumen kategori dan daftar `end_action` | `[DOK: DD §0.3]`, `[KEPUTUSAN-158]` |
| T-09 | Perilaku: `rs_app` gagal `UPDATE`/`DELETE`/`TRUNCATE` di T, R, L; pemilik pun gagal (trigger); `rs_privacy_worker` gagal `DELETE` Log selama `retention_policy` kosong, gagal bila `end_action` tidak ada di daftar trigger, dan berhasil setelah baris kebijakan uji dengan masa habis dan `end_action` yang diizinkan; `data_key` yang sudah dimusnahkan tidak dapat diubah siapa pun; `rs_app` gagal `SELECT` di `audit_outbox`; `consent_text_version` yang `published_at`-nya terisi menolak perubahan `consent_type`, `version_label`, `content`, `effective_from`, `published_at`, dan pengisian ulang `change_notice_sent_at`; `consent_item` milik versi terbit menolak `INSERT`, `UPDATE`, soft delete, dan pemindahan ke versi lain; `INSERT` baris berlaku-mulai dengan `effective_from` lampau oleh `rs_app` ditolak; (setelah CR-014) acuan retensi DEK kedua ditolak | `[DOK: ADR-008]`, `[DOK: ADR-013 §5]`, `[KEPUTUSAN-66]`, `[KEPUTUSAN-154]`, `[KEPUTUSAN-155]`, `[KEPUTUSAN-159]` |
| T-18 | Setiap partisi audit punya trigger penolak statement, trigger baris dari induk, dan semua index induk. Hanya struktur; jumlah partisi masa depan dipantau di production (§6.2) | `[KEPUTUSAN-100]` |
| T-19 | `*_audit_writer` hanya dapat `INSERT` (termasuk `ON CONFLICT DO NOTHING`) dan memanggil `fn_chain_head`; `SELECT` langsung ditolak; `*_audit_verifier` tidak dapat `INSERT` ke `audit_event` | `[DOK: ADR-009 butir 4]` |
| T-20 | Kolom `*_enc` menolak teks terbuka (CHECK format); kolom `*_bidx` menolak panjang selain 32 byte | `[KEPUTUSAN-104]`, `[KEPUTUSAN-105]` |
| T-21 | Database `keycloak` tidak dapat dimasuki role aplikasi, dan `keycloak` tidak dapat memasuki `ruang_sehat`; role `rs_audit_*` tidak dapat memasuki `rme_audit` dan role `rme_audit_*` tidak dapat memasuki `ruang_sehat_audit` | `[KEPUTUSAN-91]` |
| T-22 | Daftar tabel L yang punya FK masuk dari tabel non-L sama dengan daftar yang diharapkan di test (snapshot). Penambahan memaksa review dan keputusan bersama PT-24 | review N05 |
| T-23 | Pemeriksaan teks berkas migrasi: tidak ada `DISABLE TRIGGER` atau `DROP TRIGGER` atas trigger penjaga (§11.4) | `[KEPUTUSAN-158]` |
| T-24 | Badan fungsi dan prosedur proyek (`pg_proc`) serta argumen trigger (`pg_trigger`) di database `rme` dan `rme_audit` hanya menyebut nama role berawalan `rme_`, dan di `ruang_sehat`/`ruang_sehat_audit` hanya `rs_`; setiap nama role di argumen trigger ada di `pg_roles` **(V8: nama kolom katalog)** | review putaran 2 catatan 4 |

T-03 dan T-05 juga dijalankan berkala terhadap staging dan production dengan role pemantauan (§3.5).

---

## 13. Butir DD §D.4 yang masih terbuka

DD §D.4 menjadwalkan verifikasi butir berikut ke dokumentasi PostgreSQL di Tahap 5 `[DOK: DD §D]`. Register sumber Tahap 5 (SRC-84–SRC-247) tidak memuat halaman untuk butir ini, dan dokumen ini tidak boleh menambah SRC. Karena itu semuanya **dipindah ke Tahap 8 Fase 1** (§14 F-P05):

| Butir DD §D.4 | Rancangan yang diusulkan untuk diverifikasi | Status |
| --- | --- | --- |
| (a) Keseimbangan jurnal, jumlah instruksi pembagian dana, jumlah baris harga terkunci | *Constraint trigger* `DEFERRABLE INITIALLY DEFERRED` yang memeriksa jumlah saat commit **(V8)** | Terbuka, sampai itu dijaga pustaka + test |
| (b) Tumpang tindih slot (A4.8) | Exclusion constraint dengan `tstzrange` dan ekstensi `btree_gist` **(V8)**; menambah ekstensi kedua (§2.2) | Terbuka |
| (c) RLS per role, termasuk tabel audit terpartisi | §5.3, §5.6, test T-11–T-17 | Rancangan ada, (V8) |
| (d) Constraint unik di tabel terpartisi | Sudah terverifikasi `[SRC-39]` | Selesai (DD) |
| (e) FK komposit dengan kolom `NULL`, FK terhadap RLS, FK pada kolom terhitung (A8.2) | Untuk `order_status_event`: kolom terhitung tersimpan `coalesce(from_status, '_start')` sebagai bagian FK ke tabel transisi **(V8)** | Terbuka, sampai itu dijaga pustaka transisi `[DOK: DD A8.2]` |
| (f) BRIN tabel audit | Tidak dipakai di rilis 1 (§6.2) | Ditunda |

Juga belum ber-SRC dan dipakai rancangan ini: batas identifier 63 byte, `set_config`/`current_setting`, `CREATE POLICY`, `pg_has_role`, trigger pada tabel terpartisi, `ALTER ROLE ... SET role`, `ALTER DEFAULT PRIVILEGES`, `CREATE INDEX CONCURRENTLY`, `CREATE PROCEDURE` dengan DDL di dalamnya, `ON CONFLICT DO NOTHING` dengan hak `INSERT` saja, kebijakan RLS `FOR DELETE`, parameter server §10, opsi pool sqlx, API aws-lc-rs, dan respons Transit `datakey`. Semua bertanda **(V8)** di tempatnya.

---

## 14. Temuan dan kontradiksi untuk orkestrator

Tidak ada yang diperbaiki diam-diam di DD (DD terkunci).

| ID | Temuan | Dampak | Usulan |
| --- | --- | --- | --- |
| F-P01 | DD §0.6 B memakai nama role yang sama untuk database audit Ruang Sehat dan RME, padahal keduanya berbagi instans (b) dan role berlaku untuk seluruh klaster **(V8)** | Nama logis DD tidak dapat dipakai apa adanya | Pemetaan nama fisik berawalan §3.2; DD tidak perlu diubah bila tabel pemetaan ini diterima |
| F-P02 | Mengaktifkan RLS di `audit_event`/`audit_event_subject` RME berlaku untuk semua role, sedangkan DD §0.6 B hanya menyebut kebijakan `audit_tenant_reader` | Tanpa kebijakan tambahan, relay, pembaca, verifikasi, dan pemilik ditolak | Kebijakan semua role §5.6 |
| F-P03 | `audit_event_subject` tidak punya `tenant_id` (DD B3), sehingga RLS tenant memerlukan subquery ke `audit_event` | Biaya query dan ketergantungan pada perilaku RLS bertingkat **(V8)** | Pakai subquery (§5.6); alternatif menambah `tenant_id` ke B3 lewat CR bila T-17 menunjukkan masalah |
| F-P04 | `data_key.retention_anchor_at` (dan `retention_category`) boleh `NULL` di DD A19.7, tetapi tidak ada role yang boleh mengubahnya setelah `INSERT` (`rs_app` S, I) | Wadah yang tanggal acuannya baru diketahui kemudian tidak pernah dapat diproses retensi | **Diputuskan orkestrator**: tabel sekali-isi `data_key_retention_anchor` / `rme_data_key_retention_anchor` (§4.12), dicatat sebagai **CR-014**, berlaku setelah disetujui di gate. Acuan `NULL` = tidak memenuhi syarat retensi; metrik DEK tanpa acuan `[KEPUTUSAN-155]` |
| F-P05 | DD §D.4 menjadwalkan verifikasi PostgreSQL di Tahap 5, tetapi SRC-84–SRC-247 tidak memuat halaman itu | Butir (a), (b), (e) masih terbuka; (b) mungkin menambah ekstensi `btree_gist` | Pindah ke Tahap 8 Fase 1 (§13); orkestrator dapat menambah SRC bila ingin menutupnya di Tahap 5 |
| F-P06 | FK proyeksi → riwayat (§4.7) dan CHECK format amplop/blind index (§4.1, §7) menambah constraint di luar DD | Perubahan skema logis kecil | Diterima review DBA putaran 1; dicatat di sini tanpa mengubah DD |
| F-P07 | ADR-021 butir 4: kredensial pemilik skema "hanya pada langkah migrasi". Detach arsip audit (DD §0.6 B: oleh `audit_migration`) tidak dapat menjadi berkas migrasi sqlx karena nilainya khusus production | Penafsiran ADR-021 | **Diputuskan orkestrator**: langkah manusia dipersempit menjadi satu pemanggilan `audit.pr_archive_detach(...)` (dan `pr_archive_drop_detached`) yang kodenya ikut migrasi, dipanggil pemilik dinamis lewat bastion dengan orang kedua (§6.5) `[KEPUTUSAN-157]`. Tafsiran "langkah migrasi" ditampilkan di gate |
| F-P08 | KEPUTUSAN-89: `db/roles/` "dijalankan pemilik skema". `CREATE ROLE` memerlukan hak yang tidak dimiliki pemilik skema | Isi `db/roles/` tidak dapat dijalankan pemilik | **Diputuskan orkestrator**: bootstrap klaster oleh superuser, idempoten, tanpa password; hak per tabel di migrasi (§3.5). Orkestrator menyelaraskan teks KEPUTUSAN-89 dan `docs/coding-standards.md` §5.3 |
| F-P09 | KEPUTUSAN-74: binary `rme-backend` hanya `api|worker`; ADR-009 butir 3 dan M-23 mewajibkan relay audit sebagai deployment terpisah; verifikasi rantai di relay melanggar ADR-009 butir 3 (DBA5-B01) | RME tanpa relay; verifikasi oleh pihak yang diperiksa | **Diputuskan orkestrator**: deployment `audit-relay` RME; `audit-verify` RS dan RME dengan identitas OpenBao sendiri (§3.3, §6.5) `[KEPUTUSAN-141]`. Orkestrator menyelaraskan KEPUTUSAN-74, `docs/coding-standards.md` §1.4, dan tabel host ADR-025 |
| F-P10 | KEPUTUSAN-79 menyebut identitas "pekerja privasi" tersendiri, tetapi daftar subcommand KEPUTUSAN-74 tidak memuatnya | Belum jelas proses pemegang `*_privacy_worker` | **Diputuskan orkestrator**: deployment `privacy-worker` RS dan RME, kunci advisory 7001004 dan 7002004 (§3.3, §6.4) `[KEPUTUSAN-153]` |
| F-P11 | DD A19.7 menyebut KEK "di KMS" dan rotasi "KMS penyedia"; kini OpenBao Transit (CR-012, ADR-025) | Rujukan istilah | Ditangani ADR-025; format `kek_ref` §7.3 |
| F-P12 | M-24 (batas hak Operator RME di database) masih terbuka; kebijakan RLS yang membaca tabelnya sendiri berisiko rekursi **(V8)** | RME-04 tetap "Sebagian" | Rancang bersama M-24 di Tahap 8 (§5.3). Kebijakan operator di `rme_data_key` sudah dipersempit ke wadah `rs_integration_credential` |
| F-P13 | Estimasi kasar volume audit Ruang Sehat untuk jendela daring 24 bulan (≈ 15–58 GB, estimasi penyusun §6.2) dapat melebihi disk `db-audit` 60 GB `[KEPUTUSAN-78]`, belum termasuk audit RME dan WAL | Risiko kapasitas audit store; bila disk penuh, relay berhenti dan event tertahan di outbox | Ukur di uji beban NFR-CAP-04; pilihan: disk/paket `db-audit` lebih besar (tambahan biaya, keputusan user) atau jendela daring lebih pendek (mengubah nilai awal ADR-009 butir 9). Tidak diputuskan di dokumen ini |
| F-P14 | CHECK `end_action` di DD A6.6/C6.9 tidak memuat tindakan "hapus baris" untuk tabel Log | Penjaga Log (§4.2 (2)) tidak punya nilai yang sah untuk mengizinkan penghapusan | Ditetapkan bersama PT-24; bila perlu nilai baru, CR atas DD |
| F-P15 | Hak pembersihan `rme_worker` atas `rme_slot_hold` dan `rme_upload_slot` tidak ada di DD §0.6 C, padahal DD §D.2 mewajibkan pembersihan (review N04) | Baris kedaluwarsa menumpuk | **Diputuskan orkestrator**: bagian CR-014 (§5.7) `[KEPUTUSAN-156]` |

---

## 15. Keputusan fisik baru

Dicatat orkestrator di `docs/decision-log.md`. Semua bertanda (V8) di badan dokumen memerlukan bukti test di Tahap 8 Fase 1.

| ID | Keputusan | Alternatif | Alasan |
| --- | --- | --- | --- |
| KEPUTUSAN-90 | Pola nama `pk_`, `fk_`, `uq_`, `uqp_`, `ix_`, `ck_`, `ex_`, `tg_`, `fn_`, `pol_`, partisi `_yYYYYmMM`; batas proyek 60 byte dengan alias tabel; test katalog menolak ≥ 61 byte | Nama bawaan PostgreSQL; batas 63 byte | Nama dapat dibaca di galat dan log; pemotongan diam-diam tertangkap |
| KEPUTUSAN-91 | Database `ruang_sehat`, `keycloak`, `ruang_sehat_audit`, `rme_audit`, `rme`; satu skema bisnis (`app`/`audit`) + `util` + `ext`; `public` dihapus; database milik superuser bootstrap; `CONNECT`/`TEMP`/`EXECUTE` dicabut dari `PUBLIC`; `search_path` per role | Skema per modul; skema `public` | FK lintas modul banyak; permukaan serangan kecil; role migrasi tidak dapat menghapus database |
| KEPUTUSAN-92 | Ekstensi hanya `pg_trgm` di skema `ext`, dibuat saat bootstrap; tanpa `pgcrypto`; `uuidv7()` tidak dipakai sebagai nilai bawaan | Ekstensi dibuat migrasi; `pgcrypto` | Role migrasi bukan superuser; enkripsi di aplikasi (ADR-013) |
| KEPUTUSAN-93 | `id` tanpa nilai bawaan; `created_at DEFAULT now()`; `updated_at` diisi pernyataan; data acuan memakai UUID literal; FK tanpa `CASCADE` | Default `uuidv7()`; trigger penyentuh | ADR-002; bug ID kosong terlihat; ID acuan sama di semua lingkungan |
| KEPUTUSAN-94 | Kelas, modul, alias, kategori log di komentar tabel; kolom "Anonimkan" di komentar kolom; test katalog membandingkan hak/trigger dengan kelas | Berkas manifest terpisah; checklist manual | Aturan DD §0.6 diperiksa mesin; penanda ikut migrasi |
| KEPUTUSAN-95 | Trigger penolak T/R tingkat statement (UPDATE OR DELETE dan TRUNCATE terpisah); L: tolak UPDATE/TRUNCATE + penjaga DELETE tingkat baris dengan argumen kategori dan kolom acuan; fungsi `SECURITY INVOKER`, `search_path` tetap, kode pesan tetap | Trigger tingkat baris; satu fungsi per tabel | Statement kosong pun tertolak dan terlihat; retensi dinilai per baris; satu pustaka |
| KEPUTUSAN-96 | Trigger satu arah `data_key`: hanya kolom kunci yang boleh berubah, cabang per role, `shredded_at := now()`; `*_key_rotation` tanpa login tetap | Role rotasi berlogin tetap | DEK tidak hidup kembali; waktu pemusnahan dari server; hak rotasi hanya saat prosedur |
| KEPUTUSAN-97 | Nama role fisik berawalan sistem; grup `NOLOGIN` + login per proses; atribut minimum; password app di KV (rotasi dengan verifier SCRAM ter-hash di klien); pemilik skema lewat kredensial dinamis OpenBao `IN ROLE` + `SET role` + `SET search_path`, pencabutan hanya `DROP ROLE`, penjaga `current_user`; koneksi OpenBao per database audit, dibatasi `pg_hba` ke host OpenBao, tanpa pencatatan teks statement; `db/roles/` = bootstrap superuser idempoten tanpa password | Satu role login per kelas; pemilik berlogin tetap | Role berlaku per klaster; atribusi per proses; objek tidak dimiliki role dinamis; ADR-021; review N01, N02, N08 |
| KEPUTUSAN-98 | RLS RME: `set_config('rme.fasyankes_id', $1, true)` per transaksi lewat `with_tenant_tx`; fungsi konteks `NULLIF` gagal-tertutup; kebijakan permisif per role (termasuk `rme_key_rotation` hanya baris belum dimusnahkan dan `rme_operator` di `rme_data_key` hanya wadah `rs_integration_credential`); kebijakan eksplisit untuk pemilik; larangan konteks tingkat sesi diuji | `SET` tingkat sesi; `BYPASSRLS` untuk role lintas tenant | RME-02, H-12; pemilik tunduk `FORCE` [SRC-34]; review N03 |
| KEPUTUSAN-99 | RLS audit RME di tabel induk untuk semua role; pembaca tenant hanya E-05 fasyankesnya; hak hanya di induk; fungsi konteks juga di `rme_audit`; cadangan fungsi baca per tenant | RLS hanya untuk pembaca tenant | RLS aktif berlaku untuk semua role; ADR-009 butir 8, ADR-012 butir 9 |
| KEPUTUSAN-100 | Partisi audit bulanan UTC dibuat migrasi sampai 36+ bulan ke depan dengan tanggal literal; `audit-verify` hanya memantau (peringatan < 6 bulan, pemantauan production, bukan test); tanpa partisi default; trigger statement di setiap partisi + trigger baris di induk; penanda kelas `A` | Job membuat partisi lewat fungsi `SECURITY DEFINER`; partisi default | Tanpa DDL runtime (ADR-021, DD §0.6 B); kegagalan terlihat dan event tertahan di outbox; review N09 |
| KEPUTUSAN-101 | Arsip: verifikasi terhadap kepala rantai di WORM dan ekspor oleh `audit-verify` ke WORM dengan hash; detach + manifest lewat prosedur `pr_archive_detach` (KEPUTUSAN-157); tabel lepas ke `audit_detached` dan di-drop hanya setelah uji pulih + persetujuan | Detach dalam berkas migrasi; drop segera | Migrasi harus sama di semua lingkungan; jejak dan kemampuan pulih (AUD-03) |
| KEPUTUSAN-102 | `audit.fn_chain_head()` `SECURITY DEFINER` untuk baca sempit kepala rantai; `seq` dihitung relay tanpa sequence; genesis `prev_hash` 32 byte nol; `recorded_at = greatest(now(), head.recorded_at)`; `UQ (seq)` sebagai penjaga cabang | View; sequence database | F-02; `seq` tanpa celah; rentang per partisi tetap urut |
| KEPUTUSAN-103 | Registri kunci advisory (7001001–7001004 RS, 7002001–7002004 RME, termasuk `audit-verify` dan `privacy-worker`); kunci dipegang koneksi khusus yang juga memproses batch; relay memakai `ON CONFLICT (event_id) DO NOTHING` + pemeriksaan jumlah baris | Kunci dari pool; kunci tingkat transaksi | Koneksi putus = kunci lepas dan batch gagal bersamaan; review N06 d |
| KEPUTUSAN-104 | Amplop v1: versi 1 byte + nonce 12 + ciphertext + tag 16; AAD berpanjang-prefiks berisi label, konteks logis, sistem, ID baris, `data_key_id`; CHECK panjang ≥ 29 dan byte pertama `0x01` | Tanpa AAD; nama tabel fisik di AAD; tanpa CHECK | Mencegah pemindahan ciphertext; tahan ganti nama tabel; teks terbuka tertolak |
| KEPUTUSAN-105 | Blind index HMAC-SHA256 32 byte utuh, label tujuan, kunci terpisah per tujuan dan per sistem, versi kunci eksplisit di KV | Dipotong; satu kunci bersama | Kebocoran satu kunci tidak menjalar; rotasi terukur |
| KEPUTUSAN-106 | DEK 256 bit dari Transit `datakey`; `wrapped_dek` = ciphertext Transit apa adanya; `kek_ref` `openbao-transit:<mount>:<kunci>:v<versi>`; satu kunci Transit per sistem; bungkus ulang hanya lewat prosedur `*_key_rotation` | Mengurai format ciphertext; satu kunci untuk dua sistem | Tidak bergantung format internal; isolasi RS/RME |
| KEPUTUSAN-107 | Nomor `RS-/RX-/TK-/DS-YYMMDD-XXXXXX` dan kode check-in 8 karakter, alfabet 32 karakter tanpa I/L/O/U, acak dari RNG aws-lc-rs, ulang saat bentrok, CHECK regex | Sequence; UUID dipendekkan | Tidak membocorkan volume; dapat diketik; RX-01 |
| KEPUTUSAN-108 | Pengambilan job dengan sewa (`running` + `locked_until`, `SKIP LOCKED`); penyelesaian dipagari `status = 'running' AND locked_by`; penyapu mengembalikan atau menggagalkan (`max_attempts`); sewa outbox = memajukan `available_at`; outbox audit dibaca tanpa kursor | Menahan kunci baris selama pengerjaan | Transaksi pendek; tahan pekerja mati; tidak ada event terlewat; review N06 |
| KEPUTUSAN-109 | Index usulan §9.3 dan pengaturan autovacuum tabel O; `fillfactor` tidak diturunkan | Tanpa index pembersihan | Pembersihan DD §D.2 tanpa pemindaian penuh; divalidasi uji beban |
| KEPUTUSAN-139 | Nilai awal server, batas waktu per role, dan pool §10 (termasuk deployment `audit-verify` dan `privacy-worker`); TLS 1.3 `verify-full`; `scram-sha-256` `hostssl` saja; UTC; log tanpa nilai parameter dan tanpa teks statement role admin OpenBao; agen metrik tanpa teks query; ambang disk 70%/85%; tanpa PgBouncer | TLS 1.2; PgBouncer transaksi | ADR-013 butir 1, ADR-010, ADR-005, NFR-PERF; kunci advisory sesi; review N08, N10 |
| KEPUTUSAN-140 | Aturan migrasi §11: satu direktori per skema (audit bersama dengan pemetaan role), penjaga `current_user` + `lock_timeout`, DDL dan DML terpisah, `verify.sh` menjalankan migrasi dengan role dinamis tiruan; T/R/L tanpa backfill dan **tanpa pengecualian**: koreksi T/R hanya baris pembalik atau versi baru, L hanya penghapusan retensi; koreksi fisik kelak lewat CR atas ADR-004/ADR-008 | Direktori audit terpisah per database; jalur `DISABLE TRIGGER` (ditolak, DBA5-B02) | Skema audit tidak menyimpang; migrasi gagal cepat; ADR-004, ADR-008 |
| KEPUTUSAN-141 | Relay audit per sistem (`rs-backend audit-relay`, `rme-backend audit-relay`) hanya memegang `*_audit_relay_login` + `*_audit_writer_login`. Verifikasi rantai harian dan ekspor arsip di deployment `audit-verify` per sistem dengan identitas OpenBao sendiri, hanya `*_audit_verifier_login`, mencocokkan rantai dengan kepala rantai yang dibaca langsung dari bucket WORM, dan mengirim peringatan ke security log secara mandiri | Verifikasi di deployment relay (ditolak, DBA5-B01); verifikasi di worker bisnis | ADR-009 butir 3 dan 5: pihak yang menulis rantai tidak boleh memverifikasinya sendiri; M-23 |
| KEPUTUSAN-142 | FK komposit proyeksi `(<entitas>_id, version, status)` → riwayat `UQ (<entitas>_id, version, to_status)` (usulan, review DBA) | Hanya pembandingan harian | Proyeksi tidak dapat menunjuk status yang tidak pernah tercatat (memperkuat ADR-008 butir 4) |
| KEPUTUSAN-153 | Deployment `privacy-worker` per sistem (`rs-backend`, `rme-backend`) dengan identitas OpenBao sendiri, hanya `*_privacy_worker_login` dan izin hapus object storage, tanpa Transit `decrypt`/`datakey`, penjadwalan internal, satu aktif lewat kunci 7001004/7002004 | Job privasi di worker bisnis | Satu deployment satu kredensial berhak khusus (KEPUTUSAN-79); worker bisnis tidak dapat memusnahkan DEK; F-P10 |
| KEPUTUSAN-154 | Trigger `tg_consent_text_version_published_lock`: setelah `published_at` terisi, `consent_type`, `version_label`, `content`, `effective_from`, `published_at` tidak dapat diubah dan `change_notice_sent_at` hanya diisi sekali; trigger `tg_consent_item_published_lock` menolak `INSERT`/`UPDATE`/soft delete butir bila versi induk (lama atau baru) sudah terbit | Hanya `fn_effective_row_lock`; kunci `consent_item` sebagai usulan | DD A3.1; integritas bukti persetujuan setelah pemberitahuan (US-104 AC4); DBA5-B03 |
| KEPUTUSAN-155 | Tabel sekali-isi `data_key_retention_anchor` dan `rme_data_key_retention_anchor` (kelas T, PK = `data_key_id`; ditolak bila `data_key.retention_anchor_at` sudah terisi, dan kategori wajib sama bila `data_key.retention_category` sudah terisi; RLS + FK komposit di RME; pengisian RME oleh `rme_app` saja, `rme_worker` tanpa hak); acuan `NULL` = tidak memenuhi syarat retensi; metrik DEK tanpa acuan > 30 hari. **Berlaku setelah CR-014 disetujui di gate** | `UPDATE` sekali-isi oleh `rs_app` (ditolak); acuan diturunkan saat job berjalan | DD §0.6 A, A19.7, ADR-013 §5, KEPUTUSAN-66 tetap utuh; gagal-tertutup; F-P04 |
| KEPUTUSAN-156 | Pembersihan lintas tenant oleh `rme_worker`: S per kolom (`id`, `expires_at`, plus `bucket`, `object_key` untuk slot unggah) + D dengan kebijakan `FOR SELECT`/`FOR DELETE` `USING (expires_at < now())` di `rme_inbound_event` (pelengkap DD) serta `rme_slot_hold` dan `rme_upload_slot` (**berlaku setelah CR-014**) | Pembersihan oleh `rme_app` per tenant | DD §D.2 dapat dijalankan tanpa membuka baris yang masih berlaku; review N03 d, N04 |
| KEPUTUSAN-157 | Prosedur `audit.pr_archive_detach(...)` dan `audit.pr_archive_drop_detached(...)` milik pemilik skema audit, `EXECUTE` dicabut dari semua role, kodenya ikut migrasi; memeriksa parameter bulan adalah awal bulan, umur partisi, verifikasi `match` terakhir, jumlah baris `audit_event` dan `audit_event_subject`, rentang `seq`, `boundary_event_hash`, lalu detach + manifest + pindah skema; dipanggil pemilik dinamis lewat bastion dengan orang kedua; prefiks nama `pr_` | Rangkaian SQL manual di bastion; detach di berkas migrasi | Langkah manusia sempit dan terperiksa; migrasi tetap sama di semua lingkungan; F-P07 |
| KEPUTUSAN-158 | Pemeriksaan teks `verify.sh` menolak berkas migrasi yang memuat `DISABLE TRIGGER` atau `DROP TRIGGER` atas trigger penjaga (T-23), ditambah T-08 memastikan trigger ada dan aktif; event trigger di skema `audit` dievaluasi Tahap 8 | Hanya checklist review | Larangan DBA5-B02 ditegakkan mesin |
| KEPUTUSAN-159 | Trigger `BEFORE INSERT` `fn_effective_row_no_backdate` di semua tabel pola berlaku-mulai: `effective_from >= now()` kecuali oleh pemilik skema (seed migrasi); perubahan segera memakai `now()` server | Tanpa larangan; toleransi waktu | Nilai yang berlaku pada instan lampau tidak dapat diubah lewat baris baru (AB-17, DD §0.8); review N07 |

---

## 16. Rancangan fisik pembayaran invoice korporat (CR-057; Paket 1A/1B dimigrasi 2026-12-09, 1C 2026-12-10, sisanya belum)

Status: **rancangan untuk review DBA**, tanpa berkas migrasi (CR-057 Paket 0, 2026-12-09). Isi logis di DD A22 (termasuk perubahan A20 status pesanan), A5.4, A5.5, A6.4; keputusan di ADR-036. Semua butir bertanda (V8) wajib dibuktikan test katalog dan test negatif di paket implementasinya (T1: review code-reviewer, keamanan, DBA).

### 16.1 Urutan migrasi per paket

| Paket | Migrasi (direktori `db/migrations/app`) | Isi |
| --- | --- | --- |
| 1A | `partner_bank_account`, `partner_bank_account_decision` | Tabel A5.4/A5.5 dengan tambahan CR-057; wadah kunci `partner_bank_account` sudah ada di CHECK `data_key`. **Terlaksana** `20261209500000_partner_settlement_account.sql`: indeks unik parsial Menunggu/Aktif per klinik dan ID settlement Aktif, trigger penjaga (kolom tetap, transisi hanya lewat keputusan, `ck_pba_soft_delete_guard`), empat mata `ck_pba_decision_four_eyes` + FK komposit `fk_pba_decision_account_entered_by`; juga `partner_corporate_agreement` (KEPUTUSAN-1650–1657, 1662) |
| 1B | `partner_tax_profile`, `platform_tax_profile`, `corporate_fee_tax_treatment`, `corporate_order_tax_lock` | Pola berlaku-mulai §4 dan trigger `fn_effective_row_no_backdate` (KEPUTUSAN-159); tabel T 1:1 harga terkunci. **Terlaksana** `20261209510000_corporate_tax_settings.sql`: constraint trigger tertunda (harga terkunci wajib punya kunci pajak), trigger `ck_co_tax_lock_matches_price_lock` dan `ck_co_tax_lock_effective_settings` (tanpa cek `deleted_at`, KEPUTUSAN-1661), CHECK `ck_co_price_lock_tax_base` diganti NOT VALID lalu VALIDATE |
| 1C | `payment_method_fee` | Kolom `segment` (DDL `ADD COLUMN ... NOT NULL DEFAULT 'patient'`, lalu CHECK konsistensi `charged_to`) dan penggantian UQp. **Terlaksana** `20261210300000_payment_method_fee.sql` dengan penyesuaian: tabel A6.4 ternyata belum pernah dimigrasi, sehingga dibuat langsung dalam bentuk akhir (kolom `segment` wajib **tanpa** nilai bawaan karena tidak ada baris lama; UQp `(segment, method_code, effective_from)`); CHECK `ck_payment_method_fee_segment_charged_to`, `ck_payment_method_fee_qris_charged_to` [SRC-24], tambahan `ck_payment_method_fee_corporate_non_qris` (korporat non-QRIS hanya `payer`, ADR-036 butir 5), `ck_payment_method_fee_corporate_method` (korporat hanya `QRIS`, `CREDIT_CARD`, `VIRTUAL_ACCOUNT_*`, `[USER]` P3), `ck_payment_method_fee_components` (komponen sesuai `fee_type`); trigger berlaku-mulai §4.2 (3); modul Pembayaran (docs/04-arsitektur.md §3) |
| 3A | `b2b_payment_attempt`, `b2b_payment_attempt_gateway_ref`, `b2b_payment_attempt_status_event`, `b2b_payment_attempt_state`, `b2b_fund_split_instruction_line`; penggantian isi fungsi `app.fn_b2b_inv_state_payment_guard()` (trigger `tg_b2b_inv_state_payment_guard`, migrasi `20261207950000_bank_statement_allocation.sql`) | Kelas T/R/P standar; isi fungsi diganti lewat `CREATE OR REPLACE FUNCTION` di migrasi baru tanpa `DROP TRIGGER` atas trigger penjaga (KEPUTUSAN-158). Cabang lama (Lunas bila alokasi Berlaku = total, `ck_b2b_inv_state_paid_allocations`; batal ditolak bila ada alokasi aktif, `ck_b2b_inv_state_cancel_allocations`) dipertahankan; cabang baru: Lunas bila ada tangkapan = total, batal ditolak bila ada percobaan aktif (`ck_b2b_inv_state_cancel_attempt`) |
| 3B | `b2b_payment_receipt`, `b2b_payment_capture`; kode tujuan jurnal baru | CHECK kode tujuan jurnal diperluas lewat expand/contract (§11) |
| 4A | `b2b_invoice_issuer`, `b2b_invoice_tax_invoice_ref`; kolom rekening `b2b_invoice` menjadi opsional | `ALTER COLUMN ... DROP NOT NULL` hanya bersama penguatan trigger `tg_b2b_invoice_from_price_lock` di migrasi yang sama: rekening wajib terisi bila tanpa baris issuer dan wajib NULL bila invoice kanal payment gateway (pemeriksaan baris issuer di trigger `AFTER INSERT ... DEFERRABLE INITIALLY DEFERRED`, keputusan DBA). `b2b_invoice_tax_invoice_ref` sudah terlaksana di US-1926. **Terlaksana** `20261221100000_b2b_invoice_issuer.sql` (usulan KEPUTUSAN-1950): penguatan dipisah dari `tg_b2b_invoice_from_price_lock` (isinya tidak diubah) menjadi CHECK `ck_b2b_invoice_bank_all_or_none` (NOT VALID lalu VALIDATE), constraint trigger tertunda `tg_b2b_invoice_requires_issuer` (`ck_b2b_invoice_issuer_required`: invoice tanpa rekening wajib punya penerbit saat commit) dan trigger `BEFORE INSERT` `tg_b2b_inv_issuer_guard` di tabel penerbit (`ck_b2b_inv_issuer_invoice_without_bank`, `ck_b2b_inv_issuer_partner_matches_price_lock`, `ck_b2b_inv_issuer_npwp_matches_tax_lock`); FK komposit tenant `(b2b_invoice_id, corporate_client_id)`; kolom `issuer_is_pkp` data dictionary tidak dibuat (status PKP sudah terkunci di `corporate_order_tax_lock` dan tidak ditampilkan ke HR, review B-1). Test `db/test/tabel-app-a20.sql` bagian 6 dan 15b |
| 4A lanjutan (TD-872) | Isi `app.fn_b2b_inv_issuer_guard()` diganti: invoice yang ada tetapi pesanannya tanpa `corporate_order_price_lock` ditolak `ck_b2b_inv_issuer_requires_price_lock` (23514); pasangan invoice-perusahaan yang tidak ada tetap diserahkan ke FK komposit tenant | **Terlaksana** `20261221910000_b2b_invoice_issuer_requires_price_lock.sql`: `CREATE OR REPLACE FUNCTION` tanpa `DROP TRIGGER` (KEPUTUSAN-158), tanpa perubahan tabel, data, atau hak. Lapis pertahanan: invoice tanpa harga terkunci tidak dapat ada tanpa mematikan FK (`fk_b2b_invoice_corporate_order_id_price_lock`, `tg_b2b_invoice_from_price_lock`); test memakai mode replika. Panjang alamat penerbit dari batas sumber rekanan paling banyak 721 karakter (baris alamat 500, kota 100, provinsi 100, kode pos 16, pemisah 5) di bawah `ck_b2b_inv_issuer_address` 800; batas sumber dikunci `db/test/tabel-app-a20.sql` bagian 15b |
| 5A | `b2b_fund_split_report_line` | Setelah PT-36 menyebut sumber dan format laporan |
| 5 (US-1924) | `b2b_payment_reconciliation_run`, `b2b_payment_reconciliation_item`; `b2b_payment_receipt.confirmation_source`; index `ix_b2b_pay_capture_created_at` | **Terlaksana** `20261217500000_b2b_payment_reconciliation.sql`: kelas T standar (rs_app SELECT, INSERT; trigger penolak), UQp satu putaran terjadwal per `business_date`, CHECK tingkat temuan terkunci per jenis dan temuan biaya diturunkan dari nominal; `payment_gateway_notification_id` penerimaan `DROP NOT NULL` bersama CHECK berpasangan dengan `confirmation_source` (`ADD COLUMN ... DEFAULT 'notification'` lalu `DROP DEFAULT`, tanpa penulisan ulang tabel). Test `db/test/tabel-app-a22-rekonsiliasi.sql` |
| 5B | `b2b_manual_settlement_note`, `b2b_manual_settlement_note_decision`, `corporate_order_manual_closure`, `corporate_order_manual_closure_decision`; perluasan CHECK status pesanan korporat dengan `closed_manually` | Kolom teks bebas terenkripsi (wadah baru `manual_settlement_note` dan `order_manual_closure`, CHECK `data_key` diperluas). CHECK status di `corporate_order_status_event` dan `corporate_order_state` diganti lewat `DROP CONSTRAINT` + `ADD CONSTRAINT ... NOT VALID` lalu `VALIDATE CONSTRAINT` di migrasi yang sama (tabel T/R tidak di-UPDATE, ADR-004; §11.3). Trigger `BEFORE INSERT` baru di riwayat status pesanan untuk `closed_manually` (asal status, pelaku, keputusan cocok, terminal) |
| Ganti metode (owner 2026-12-18) | Perluasan CHECK status percobaan dengan `cancelled` (`b2b_payment_attempt_status_event`, `b2b_payment_attempt_state`, `b2b_payment_reconciliation_item`); isi `app.fn_b2b_pay_attempt_status_chain()` diganti (`created`/`instruction_issued` → `cancelled`, tanpa transisi keluar) | **Terlaksana** `20261218300000_b2b_payment_attempt_method_switch.sql`: `ck_b2b_pay_attempt_status_event_cancelled` (hanya pelaku `corporate_admin` dengan alasan `method_switched`); expand §11.3 tanpa perubahan data, kolom, indeks, atau hak |
| Dana ke instruksi yang diganti (owner 2026-12-18 jawaban B, TD-756(d)) | Transisi `cancelled` → `captured` hanya bila event terakhir beralasan `method_switched` (isi `app.fn_b2b_pay_attempt_status_chain()` diganti); `ck_b2b_pay_attempt_status_event_from_status_value` diperluas dengan `cancelled`; `ck_b2b_pay_attempt_status_event_cancelled` = (`corporate_admin`, `method_switched`) atau (`system`, `invoice_paid`: instruksi aktif lain ditutup saat invoice dilunasi) | **Terlaksana** `20261218400000_b2b_payment_attempt_paid_after_switch.sql`; expand §11.3 tanpa perubahan data, kolom, indeks, atau hak |

### 16.2 Constraint kunci (V8)

- `ck_b2b_pay_attempt_amount`: `invoice_amount_idr + fee_idr = amount_idr`, semua `BETWEEN 0 AND 999999999999`, `amount_idr > 0`.
- `ck_b2b_pay_attempt_qris_fee`: metode QRIS → `fee_idr = 0` (HR tidak dikenai biaya, `[USER]` Q1 = B).
- `uqp_b2b_pay_attempt_state_active`: `UNIQUE (b2b_invoice_id) WHERE status IN ('created','instruction_issued')` di proyeksi; pembuatan percobaan mengunci `b2b_invoice_state` `FOR UPDATE` lebih dulu (urutan kunci sama dengan pembatalan pesanan dan invoice pengganti, supaya tidak deadlock).
- `uq_b2b_pay_capture_invoice`: `UNIQUE (b2b_invoice_id)`; `uq_b2b_pay_receipt_gateway_tx`: `UNIQUE (gateway_transaction_ref)`.
- `ck_b2b_split_line_value`: `value_idr > 0`; FK komposit `(b2b_payment_attempt_id, amount_idr)` ke percobaan dengan CHECK `value_idr <= attempt_amount_idr` lewat kolom salinan.
- `ck_pba_decision_four_eyes`: `created_by <> entered_by` (A5.5); `ck_pba_decision_gateway_checked`.
- `ck_co_manual_closure_decision_four_eyes`: `decided_by <> requested_by`; `ck_co_status_event_closed_manually` (dinaikkan trigger, `check_violation`): asal `paid_awaiting_schedule`/`scheduled`, pelaku `rs_admin` = penyetuju keputusan `approved` yang cocok; `ck_co_status_event_after_closed_manually`: tidak ada versi sesudah `closed_manually` (KEPUTUSAN-1639).
- `ck_b2b_inv_state_paid_capture` (pengganti `ck_b2b_inv_state_paid_allocations` untuk kanal baru): diperiksa trigger penjaga dengan nama constraint tetap agar kode aplikasi dapat memetakan galat (pola US-1910).
- Hak: T dan R `rs_app` S, I; P `rs_app` S, I, U; trigger penolak UPDATE/DELETE/TRUNCATE (KEPUTUSAN-95); `rs_privacy_worker` tanpa hak kecuali kolom terenkripsi `summary_enc` (shred lewat DEK).

### 16.3 Butir yang diputuskan DBA saat paket

- `corporate_order_tax_lock` sebagai tabel anak 1:1 (rekomendasi) atau kolom baru di `corporate_order_price_lock` (baris lama tanpa nilai).
- Penegakan "kolom rekening `b2b_invoice` NULL ⇔ ada `b2b_invoice_issuer`" lewat trigger tertunda atau kolom penanda kanal di `b2b_invoice`.
- Penyimpanan URL Checkout: terenkripsi per wadah atau tidak disimpan (diambil ulang lewat cek status).
- Nama alias tabel ≤ 60 byte untuk nama constraint (KEPUTUSAN-90): usulan `b2b_pay_attempt`, `b2b_pay_attempt_ref`, `b2b_split_line`, `b2b_pay_receipt`, `b2b_pay_capture`, `b2b_inv_issuer`, `b2b_inv_tax_ref`, `b2b_manual_note`, `co_tax_lock`, `co_manual_closure`, `co_manual_closure_dec`.
- Bentuk "satu pengajuan penutupan menunggu per pesanan": UQ parsial atas proyeksi status pengajuan atau penjaga di transaksi yang mengunci `corporate_order_state` `FOR UPDATE`.

## 17. Hasil lab (US-901 slice 1, migrasi `20261223990000_lab_result.sql`)

Rincian kolom dan constraint ada di DD A10.7, A10.8, A19.5, dan A19.6; bagian ini hanya mencatat pola fisik yang dipakai (TD-1109).

- **FK komposit ke pendaftaran milik rekanan pengirim**: `lab_result (patient_order_id, order_kind, partner_id)` → `patient_order (id, order_kind, partner_id)` (`uq_patient_order_id_order_kind_partner_id`), dengan `order_kind` ber-CHECK `= 'lab_registration'`. Pola sama dengan `appointment`: aturan "hanya pendaftaran LAB milik rekanan pengirim" (US-901 AC2, ADR-014 butir 3) dijaga database, bukan hanya aplikasi. Jalur RME → A10 wajib memakai rekanan pemilik pendaftaran.
- **Rantai versi lurus**: `lab_result_version.previous_version` kolom terhitung `STORED` (`version - 1` untuk versi > 1) ber-FK ke `UQ (lab_result_id, version)` tabel yang sama. Versi n hanya dapat ditulis bila versi n-1 ada; pesan bersamaan yang menulis versi sama ditolak `uq_lab_result_version_lab_result_id_version` dan dijawab sementara oleh aplikasi.
- **Satu berkas satu versi**: `UQ (pdf_file_id)`, sekaligus pelayan FK ke `stored_file`.
- **CHECK amplop** (§4.1 butir 5) pada `payload_enc` dan `correction_reason_enc`; `payload_schema_version >= 1` (versi PDF saja diisi 1, lihat DD A10.8).
- **Wadah DEK** `lab_result` per hasil lewat FK komposit `(data_key_id, id)` → `data_key (id, container_id)` dan `UQ (data_key_id)`.
- **Kelas T**: `rs_app` S, I; `rs_privacy_worker` S per kolom ID/FK/`created_at`/`pdf_file_id`; trigger penolak UPDATE/DELETE/TRUNCATE.
- **`upload_slot.owner_partner_id`**: kolom `NULL` + FK dan `ck_upload_slot_owner` (`num_nonnulls(owner_account_id, owner_partner_id) <= 1`) dengan pola `NOT VALID` lalu `VALIDATE` (§11.3); tanpa index (§4.1 butir 3 dan 4; kuota per rekanan TD-1102 akan membutuhkannya).

## 18. Pemesanan sesi konsultasi (US-304, migrasi `20261224600000`, `20261224610000`, `20261224820000`)

Rincian kolom ada di DD A4.8, A7.11, A8.6, A8.8, A8.9, dan A9.1; bagian ini hanya mencatat pola fisik (TD-1308). Sumber rancangan: ADR-038.

- **Tabel baru**: `consultation_tax_treatment` (M, modul `catalog`), `consultation_session` (T, modul `consultation`), `order_parameter_snapshot` (T, modul `ordering`).
- **Penjaga slot** `tg_consultation_slot_booking_guard` (BEFORE UPDATE `consultation_slot`): transisi `booked_order_id` NULL → X hanya untuk pesanan `confirmed` yang sesinya merujuk slot itu dengan jam sama, X → NULL hanya untuk `cancelled_by_patient`/`cancelled_by_partner`, X → Y ditolak (`ck_consultation_slot_booking`); kolom jadwal dan pengisian `deleted_at` beku selama slot dipesan atau ditahan (`ck_consultation_slot_held_frozen`). Trigger diperlukan karena `rs_app` punya UPDATE penuh atas tabel M.
- **Satu sumber harga**: `num_nonnulls(partner_service_price_id, consultation_rate_id) = 1` di `order_price_quote` dan `order_price_lock`, ditambah trigger BEFORE INSERT `fn_order_price_source_guard` yang mencocokkan jenis pesanan dan pemilik tarif (`ck_order_price_source_kind`).
- **Penahanan slot konsultasi**: `inventory_hold.hold_kind = 'consultation_slot'` dengan CHECK target `ck_inventory_hold_target`, `UQp (consultation_slot_id)`, dan FK komposit `(patient_order_id, consultation_slot_id)` → `consultation_session` (MATCH SIMPLE: baris `partner_slot` tidak diperiksa).
- **Percobaan bayar di dalam penahanan**: `fn_payment_attempt_order_guard` (BEFORE INSERT `payment_attempt`) menolak percobaan pesanan konsultasi tanpa baris `inventory_hold` yang masih berlaku pada `created_at` percobaan (`ck_payment_attempt_within_hold`).
- **Sesi**: FK komposit `(patient_order_id, order_kind)` → `patient_order (id, order_kind)`; `(consultation_slot_id, health_worker_id, consultation_mode)` → `consultation_slot` UQ baru; dua DEK berbeda dengan penjaga wadah (`consultation_chat` dan `consultation_clinical`).
- **Snapshot parameter terikat ke baris sumber** (paket 2, TD-1312, migrasi `20261224820000`): `business_parameter` mendapat `uq_business_parameter_id_definition_value UNIQUE (id, param_code, scope_key, value_number, unit)` sebagai sasaran `fk_order_parameter_snapshot_business_parameter_value` (FK komposit lima kolom, NO ACTION). FK lama `fk_order_parameter_snapshot_business_parameter_id` tetap (expand saja). Aman karena baris parameter yang sudah berlaku dikunci `util.fn_effective_row_lock` dan snapshot hanya dibuat dari baris yang berlaku.
- **Lingkup salinan PB-01 = jenis pesanan** (TD-2805, migrasi `20261229100000`): trigger BEFORE INSERT FOR EACH ROW `tg_order_parameter_snapshot_pb01_scope` memanggil `app.fn_order_parameter_snapshot_pb01_scope()` (SECURITY INVOKER, `SET search_path = pg_catalog, pg_temp`, EXECUTE dicabut dari PUBLIC). Baris `param_code = 'pb_01'` ditolak `check_violation` `ck_order_parameter_snapshot_pb01_scope` bila `scope_key` berbeda dari `patient_order.order_kind` lewat `order_price_lock.patient_order_id`; baris lain lolos tanpa baca. Tanpa kunci baris karena `patient_order` dan `order_price_lock` kelas T (jenis pesanan tidak berubah). Harga terkunci yang tidak ada dibiarkan ke FK. Kunci DDL: `CREATE TRIGGER` SHARE ROW EXCLUSIVE singkat, `lock_timeout` 5 detik. Baris lama tidak divalidasi ulang (pra-go-live, penulis yang ada sudah benar, pembaca gagal-tertutup).
- **Transisi status**: seed `order_status_transition` untuk `consultation` (migrasi `20261224610000`).
- **Acuan retensi tanpa bayar**: tidak ada perubahan skema. Job `run_consultation_unpaid_anchors` (modul `ordering`) memindai `order_state` berstatus `expired` per halaman kunci `(updated_at, patient_order_id)` (`ix_order_state_status_updated_at`), mengunci proyeksi `FOR UPDATE SKIP LOCKED`, memeriksa ulang status dan ketiadaan `payment_capture` di bawah kunci, lalu menulis baris `data_key_retention_anchor` hanya untuk DEK yang belum beracuan (tabel sekali-isi).

## 19. Gambar paket jenis layanan (TD-580, migrasi `20261225820000_catalog_service_type_image.sql`)

Rincian kolom ada di DD A7.8 (TD-1340); bagian ini hanya mencatat pola fisik. Sumber: `[KEPUTUSAN-2420]`.

- **Kolom**: `service_type.image_file_id uuid NULL` (pola expand §11.3: kolom NULL tanpa nilai bawaan, baris lama tetap NULL).
- **FK** `fk_service_type_image_file_id` → `stored_file (id)` tanpa CASCADE (§4.1 butir 4).
- **Index unik parsial** `uqp_service_type_image_file_id` pada `(image_file_id) WHERE image_file_id IS NOT NULL`: satu berkas hanya dipakai satu jenis layanan dan melayani pencarian "berkas ini gambar jenis layanan mana". Tabel master kecil, jadi `CREATE INDEX` biasa di dalam transaksi.
- **Hak**: tidak berubah (`rs_app` sudah S/I/U seluruh kolom `service_type`; `rs_privacy_worker` S).
- **Kunci**: `ADD COLUMN` dan `ADD CONSTRAINT` dua perintah `ALTER` terpisah; usulan penggabungan untuk migrasi berikutnya dicatat di TD-2262.

## 20. Index laporan transaksi pasien (US-811, TD-1622, migrasi `20261226510000_ordering_status_event_reason_code_index.sql`)

Rincian di DD A8.2; bagian ini hanya mencatat pola fisik.

- **Index** `ix_order_status_event_reason_code_created_at ON app.order_status_event (reason_code, created_at)`: melayani saringan `reason_code = 'payment_captured'` + rentang `created_at` dengan pemindaian mundur (`ordering/finance_report_repo.rs`). Bukti EXPLAIN (ANALYZE) data sintetis 935.286 event: halaman pertama 116 ms -> 1,5 ms, satu bulan 85 ms -> 1,3 ms, pindai ekspor 121 ms -> 18 ms; ukuran index 33 MB (tabel 158 MB) [KEPUTUSAN-3520].
- **Kunci**: `CREATE INDEX` biasa di dalam transaksi sqlx (bukan `CONCURRENTLY`, §11.3) mengambil SHARE; INSERT transisi status tertahan selama index dibangun (`lock_timeout` hanya membatasi waktu menunggu kunci). Tabel masih kecil sebelum go-live; bila sudah besar, terapkan di jendela pemeliharaan NFR-AVL-03 (TD-2441).
- **Alternatif yang ditimbang**: partial index `(created_at, id) WHERE reason_code = 'payment_captured' AND to_status = 'confirmed'` (sekitar seperlima ukuran, tanpa beban tulis untuk event lain) tidak dipilih agar index juga melayani laporan per `reason_code` lain; ditinjau ulang bila beban tulis `order_status_event` terukur berat.

## 21. Kehadiran korporat mengikuti jadwal berlaku dan tinjauan index peserta pesanan (migrasi `20261227450000_corporate_attendance_effective_schedule.sql`, TD-1441)

Rincian kolom ada di DD A20 (`corporate_order_attendance`, `corporate_order_schedule`, `corporate_order_schedule_change`, `corporate_invitation`, `corporate_invitation_state`); bagian ini hanya mencatat pola fisik.

- **Penjaga hari layanan memakai jadwal berlaku**: `app.fn_co_attendance_guard` diganti `CREATE OR REPLACE FUNCTION` (tanpa DROP TRIGGER, KEPUTUSAN-158; pemilik, SECURITY INVOKER, `search_path`, REVOKE PUBLIC tetap). Jadwal berlaku = revisi terakhir `corporate_order_schedule_change` untuk pesanan dan perusahaan yang sama (dibaca lewat `uq_co_schedule_change_corporate_order_id_revision`, mundur satu baris), atau `corporate_order_schedule` bila belum pernah diubah; aturan yang sama dengan komentar migrasi `20261217800000` dan pembacaan aplikasi (KEPUTUSAN-1791). Sebelumnya penjaga membaca jadwal awal, sehingga jadwal yang dimajukan ditolak sampai tanggal awal dan jadwal yang dimundurkan tidak ditahan lapis database. Galat tetap `ck_co_attendance_service_day` (409 3291). Gerbang aplikasi `order_gate`/`lock_order_gate` (`corporate/order/attendance.rs`) memakai `LEFT JOIN LATERAL` revisi terakhir yang sama. Test: `db/test/tabel-app-a20-kehadiran.sql` (O4 dimajukan, O5 dimundurkan) dan `tests/corporate_attendance.rs::attendance_follows_the_latest_schedule_revision_in_both_directions`. Sejak migrasi `20261229300000` (TD-2817) penjaga dan gerbang aplikasi membaca jadwal berlaku lewat fungsi bersama `app.fn_co_effective_schedule` (§22.3); perilaku tidak berubah. Pesanan Terjadwal tanpa jadwal awal dan tanpa revisi (TD-2816): fungsi tanpa baris, penjaga menolak `ck_co_attendance_service_day`, gerbang aplikasi 409 3291 (Back Office dan Partner Integration API); test `db/test/tabel-app-a20-kehadiran.sql` (O6) dan `tests/corporate_attendance.rs::a_scheduled_order_without_any_schedule_is_rejected_by_the_gate_and_every_guard`.
- **Index FK yang tidak ditambah**: `corporate_order_schedule.created_by` dan `corporate_order_attendance.recorded_by` adalah FK aktor ke `account`; `corporate_order_attendance.partner_id` FK ke `partner` (kelas M, hapus lunak). §4.1 butir 4: index FK hanya sesuai daftar DD/§9.3, FK aktor tidak diindeks karena akun tidak pernah dihapus keras; `account` dan `partner` juga tidak punya hak DELETE untuk role mana pun, jadi pemeriksaan FK sisi induk tidak pernah berjalan, dan tidak ada query aplikasi yang menyaring kolom ini. Ketiganya juga bukan kolom depan index komposit mana pun. Catatan: `ix_co_number_created_by`, `ix_co_schedule_change_created_by`, dan `ix_integration_outbox_partner_id` merujuk "§4.9" sebagai dasar, padahal §4.9 adalah templat kelas L; ketidaksesuaian ini diselesaikan di §23 (TD-2761; tanpa perubahan di migrasi ini).
- **TD-1441, saringan status undangan HR pada pesanan 100.000 peserta: tanpa index baru**. EXPLAIN (ANALYZE, BUFFERS) data sintetis (pesanan target 100.000 snapshot dan 103.000 undangan; total 600.000 snapshot dan 609.000 undangan): saringan "Perlu tindakan" 338–430 ms, ringkasan jumlah 300–407 ms, halaman tanpa saringan 86–146 ms (mesin pengembangan dengan beban agent lain). Biaya utamanya bersifat O(peserta pesanan): status HR bergantung pada waktu acuan `now` (`expired`), sehingga semua undangan terbaru pesanan harus diurutkan/diunikkan dan digabung ke semua snapshot sebelum disaring; index tidak dapat menjadikannya sublinear. Kandidat yang diukur: index penutup `corporate_invitation (corporate_order_id, corporate_participant_id, created_at DESC, id DESC) INCLUDE (corporate_client_id, expires_at)` (61 MB, index-only scan tanpa heap) dan `corporate_invitation_state (corporate_order_id, corporate_invitation_id) INCLUDE (corporate_client_id, status)` (49 MB, hanya terpakai bila join state ditambah `s.corporate_order_id = $1`): gabungan keduanya 241–261 ms, penghematan 15–30% (masih dalam rentang derau ukur) dengan biaya ±110 MB per 600.000 undangan dan beban tulis di setiap undangan/transisi. Index yang ada (`ix_corp_inv_order_participant_created_at`, `pk_corporate_invitation_state`, `uq_co_participant_order_id_participant_id`) sudah membatasi kerja ke satu pesanan saat pesanan target menjadi bagian kecil tabel. Ditinjau ulang lewat uji beban NFR-CAP-04 (§9.3); perbaikan struktural (ringkasan hanya di halaman pertama, atau satu query untuk halaman + jumlah) diusulkan sebagai TD. Bukti lengkap disimpan orkestrator dari scratchpad lane k27.
- **TD-2781, gerbang aplikasi basi dan kunci di penjaga kehadiran: tanpa migrasi**. Pada READ COMMITTED, `lock_order_gate` mengambil snapshot sebelum menunggu kunci `corporate_order_state`; perubahan jadwal (penjaganya mengunci baris yang sama, tanpa mengubahnya) yang di-commit selama penantian tidak terlihat gerbang, tetapi terlihat `fn_co_attendance_guard` karena pernyataan INSERT memakai snapshot baru. Penolakan penjaga (`ck_co_attendance_service_day`, `ck_co_attendance_order_status`) kini dijawab aplikasi dengan kode gerbang yang sama (409 3291/3290), bukan 409 3005 atau 503 "coba lagi" di Partner Integration API. Test deterministik (transaksi eksplisit + `pg_blocking_pids`): `tests/corporate_attendance.rs::a_schedule_postponed_while_the_recorder_waits_for_the_lock_is_rejected_by_the_database_guard`. `PERFORM ... FOR UPDATE` atas `corporate_order_state` di `fn_co_attendance_guard` **tidak ditambahkan**: kedua jalur penulis (Back Office dan rekanan) sudah mengunci baris itu lebih dulu, dan penjaga perubahan jadwal tidak memeriksa kehadiran, sehingga setiap selang-seling sisipan langsung dengan perubahan jadwal setara dengan urutan sah "kehadiran dulu, lalu jadwal diubah". Kunci itu baru diperlukan (bersama pemeriksaan kehadiran di `fn_co_schedule_change_guard`, supaya tidak terjadi write skew) bila owner memutuskan jadwal tidak boleh diubah atau pencatatan tetap terbuka sesudah sebagian kehadiran tercatat (pertanyaan owner TD-2781).

## 22. Nomor, jadwal, dan kehadiran pesanan korporat (TD-1021)

Bagian ini menyalin bentuk fisik dari berkas migrasi apa adanya (`db/migrations/app/`); bila berbeda, berkas migrasi yang benar. Keempat tabel berkelas T, modul `korporat` (submodul `corporate/order`), `id uuid` UUIDv7 dari aplikasi (ADR-002), `created_at timestamptz NOT NULL DEFAULT now()`, hak `rs_app` hanya `SELECT, INSERT` (`REVOKE ALL ... FROM PUBLIC`), dan trigger penolak `tg_<tabel>_reject_ud` (BEFORE UPDATE OR DELETE) serta `tg_<tabel>_reject_truncate` memakai `util.fn_reject_modification()` (ADR-004, KEPUTUSAN-95). Isolasi tenant lewat FK komposit `(corporate_order_id, corporate_client_id)` ke `uq_corporate_order_id_corporate_client_id` atau ke snapshot peserta (ADR-028 butir 1). Tidak ada kolom data pribadi atau data kesehatan.

### 22.1 `corporate_order_number` (alias `co_number`, migrasi `20261220500000_corporate_order_number.sql`, TD-573, `[KEPUTUSAN-1883]`)

| Kolom | Tipe | Null | Catatan |
| --- | --- | --- | --- |
| `id` | `uuid` | NOT NULL | `pk_corporate_order_number` |
| `created_at` | `timestamptz` | NOT NULL | `DEFAULT now()` |
| `created_by` | `uuid` | NULL | `fk_co_number_created_by` → `account (id)`; NULL = sistem (pengisian pesanan lama di migrasi) |
| `corporate_order_id` | `uuid` | NOT NULL | `uq_co_number_corporate_order_id` (satu nomor per pesanan; juga index join daftar/detail) |
| `corporate_client_id` | `uuid` | NOT NULL | `fk_co_number_order_client (corporate_order_id, corporate_client_id)` → `corporate_order (id, corporate_client_id)` |
| `order_number` | `text` | NOT NULL | `uq_co_number_order_number`; `ck_co_number_order_number` `~ '^PK-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$'` |

- `ck_co_number_date`: `substr(order_number, 4, 6) = to_char(created_at AT TIME ZONE 'Asia/Jakarta', 'YYMMDD')` (§8).
- Index: `ix_co_number_created_by (created_by)` (pengecualian §4.1 butir 4, TD-2761, §23).
- Nomor ditulis di transaksi konfirmasi pesanan; bentrok `uq_co_number_order_number` diulang dengan nomor acak baru di savepoint (pola KEPUTUSAN-1320). Tidak ada constraint "setiap pesanan wajib bernomor": pembacaan memakai `LEFT JOIN`, pesanan tanpa nomor tampil "-".
- Langkah 2 migrasi memberi nomor pesanan yang sudah ada (`created_at` = `created_at` pesanan, `created_by` NULL; acak dari byte 0-5 `gen_random_uuid()`, `& 31`, paling banyak 8 percobaan per pesanan).
- Pencarian HR dan Back Office memakai `strpos(order_number, $q) > 0` dengan parameter ter-bind (KEPUTUSAN-2100, KEPUTUSAN-2620); tanpa index khusus (data per perusahaan kecil; ditinjau bila uji beban menunjukkan perlu).

### 22.2 `corporate_order_schedule` (alias `co_schedule`, migrasi `20261216900000_corporate_order_schedule.sql`, US-1911)

| Kolom | Tipe | Null | Catatan |
| --- | --- | --- | --- |
| `id` | `uuid` | NOT NULL | `pk_corporate_order_schedule` |
| `created_at` | `timestamptz` | NOT NULL | `DEFAULT now()` |
| `created_by` | `uuid` | NOT NULL | `fk_co_schedule_created_by` → `account (id)`; akun admin Ruang Sehat |
| `corporate_order_id` | `uuid` | NOT NULL | `uq_co_schedule_corporate_order_id` (satu jadwal awal per pesanan) |
| `corporate_client_id` | `uuid` | NOT NULL | `fk_co_schedule_order_client (corporate_order_id, corporate_client_id)` → `corporate_order (id, corporate_client_id)` |
| `starts_at` | `timestamptz` | NOT NULL | saat mulai |
| `time_zone` | `text` | NOT NULL | salinan `partner.time_zone` saat jadwal ditetapkan (AB-40); `ck_co_schedule_time_zone` `char_length BETWEEN 1 AND 64` |

- Penjaga `tg_co_schedule_requires_paid` (BEFORE INSERT FOR EACH ROW, `app.fn_co_schedule_requires_paid()`, `SET search_path = pg_catalog, pg_temp`): proyeksi `corporate_order_state` pesanan wajib `scheduled` (`ck_co_schedule_order_scheduled`) dan pesanan wajib punya invoice berstatus `paid` (`ck_co_schedule_invoice_paid`, AB-83). Keduanya `check_violation` (23514).
- Tanpa index `created_by` (berbeda dengan `co_number` dan `co_schedule_change` yang memakai pengecualian §4.1 butir 4, §23).

### 22.3 `corporate_order_schedule_change` (alias `co_schedule_change`, migrasi `20261217800000_corporate_order_schedule_change.sql`, `[KEPUTUSAN-1791]`)

| Kolom | Tipe | Null | Catatan |
| --- | --- | --- | --- |
| `id` | `uuid` | NOT NULL | `pk_corporate_order_schedule_change` |
| `created_at` | `timestamptz` | NOT NULL | `DEFAULT now()` |
| `created_by` | `uuid` | NOT NULL | `fk_co_schedule_change_created_by` → `account (id)`; akun admin (Layanan Pelanggan) |
| `corporate_order_id` | `uuid` | NOT NULL | `fk_co_schedule_change_schedule` → `corporate_order_schedule (corporate_order_id)` (jadwal awal wajib ada) |
| `corporate_client_id` | `uuid` | NOT NULL | `fk_co_schedule_change_order_client (corporate_order_id, corporate_client_id)` → `corporate_order (id, corporate_client_id)` |
| `revision` | `integer` | NOT NULL | `ck_co_schedule_change_revision` `>= 1`; `uq_co_schedule_change_corporate_order_id_revision (corporate_order_id, revision)` |
| `starts_at` | `timestamptz` | NOT NULL | jadwal baru |
| `previous_starts_at` | `timestamptz` | NOT NULL | jadwal berlaku tepat sebelum perubahan; `ck_co_schedule_change_moved` `starts_at <> previous_starts_at` |
| `time_zone` | `text` | NOT NULL | `ck_co_schedule_change_time_zone` `char_length BETWEEN 1 AND 64` |
| `reason_code` | `text` | NOT NULL | `ck_co_schedule_change_reason_code` `IN ('clinic_declined', 'company_request')`; tanpa teks bebas (KEPUTUSAN-42) |

- Jadwal berlaku = revisi terakhir tabel ini, atau jadwal awal §22.2 bila belum ada revisi. Sejak migrasi `20261229300000` (TD-2817) aturan ini ada di SATU fungsi `app.fn_co_effective_schedule(p_corporate_order_id uuid, p_corporate_client_id uuid) RETURNS TABLE (revision integer, starts_at timestamptz, time_zone text)`: nol atau satu baris; `revision` = revisi terakhir (≥ 1) atau 0 untuk jadwal awal; tanpa baris = pesanan tanpa jadwal awal dan tanpa revisi. Kedua tabel disaring pesanan DAN perusahaan (ADR-028), lewat `uq_co_schedule_change_corporate_order_id_revision` (mundur satu baris) dan `uq_co_schedule_corporate_order_id`. `LANGUAGE sql STABLE SECURITY INVOKER`, `SET search_path = pg_catalog, pg_temp` (CR-020; karena itu tidak di-inline planner, biaya satu pemanggilan per pesanan), milik `rs_migration`, `REVOKE ALL FROM PUBLIC`, `GRANT EXECUTE` hanya ke `rs_app` (penjaga trigger berjalan sebagai role runtime; pola hak sama dengan `util.fn_current_fasyankes_id` §5.2). Pemakai: `fn_co_schedule_change_guard` (di bawah), `fn_co_attendance_guard` (§22.4), `fn_co_result_summary_guard` (§23), dan gerbang aplikasi `order_gate`/`lock_order_gate` (`corporate/order/attendance.rs`, `LEFT JOIN LATERAL app.fn_co_effective_schedule(...) es ON true`; `FOR UPDATE OF st` hanya mengunci proyeksi status). Pembacaan aplikasi lain (`repo.rs`, `schedule.rs`, `patient_services.rs`, `schedule_notice.rs`, `partner_message.rs`, `schedule_http.rs`) masih memakai `LEFT JOIN LATERAL ... ORDER BY revision DESC LIMIT 1` sendiri (di luar cakupan TD-2817). Test: `db/test/tabel-app-a20.sql` §16 (atribut dan hak), `db/test/tabel-app-a20-kehadiran.sql` (revisi 0, revisi terakhir, tanpa baris, perusahaan lain, role tanpa EXECUTE). Perubahan tanda tangan atau tipe kembalian fungsi ini wajib disertai `CREATE OR REPLACE FUNCTION` ketiga penjaga pemakainya (`fn_co_schedule_change_guard`, `fn_co_attendance_guard`, `fn_co_result_summary_guard`) di migrasi yang sama, supaya tidak ada penjaga yang memanggil tanda tangan lama (review DBA k32).
- Penjaga `tg_co_schedule_change_guard` (BEFORE INSERT FOR EACH ROW, `app.fn_co_schedule_change_guard()`): mengunci proyeksi `corporate_order_state` `FOR UPDATE`; wajib `scheduled` (`ck_co_schedule_change_order_scheduled`), invoice `paid` (`ck_co_schedule_change_invoice_paid`), serta `revision` = revisi terakhir + 1 dan `previous_starts_at` = jadwal berlaku (`ck_co_schedule_change_sequence`). Sejak migrasi `20261229300000` revisi dan jadwal berlaku dibaca lewat `app.fn_co_effective_schedule` sesudah kunci, status, dan invoice (tanpa baris = revisi 0 tanpa jadwal, ditolak `ck_co_schedule_change_sequence`, sama dengan sebelumnya). Pembacaan revisi kini juga menyaring `corporate_client_id`; setara karena `fk_co_schedule_change_order_client` mengikat setiap revisi ke perusahaan pesanan dan perusahaan yang salah sudah ditolak `ck_co_schedule_change_order_scheduled`. Test negatif tanpa jadwal: `tests/corporate_attendance.rs::a_scheduled_order_without_any_schedule_is_rejected_by_the_gate_and_every_guard`.
- Index: `ix_co_schedule_change_created_by (created_by)` (pengecualian §4.1 butir 4, TD-2761, §23). Migrasi yang sama menambah `ix_integration_outbox_entity_type_entity_id_created_at ON app.integration_outbox (entity_type, entity_id, created_at)` (penanda tindak lanjut, TD-740(a)).

### 22.4 `corporate_order_attendance` (alias `co_attendance`, migrasi `20261217700000_corporate_order_attendance.sql`, US-1912, `[KEPUTUSAN-1788]`)

| Kolom | Tipe | Null | Catatan |
| --- | --- | --- | --- |
| `id` | `uuid` | NOT NULL | `pk_corporate_order_attendance` |
| `created_at` | `timestamptz` | NOT NULL | `DEFAULT now()` |
| `corporate_order_id` | `uuid` | NOT NULL | bagian FK komposit peserta |
| `corporate_participant_id` | `uuid` | NOT NULL | bagian FK komposit peserta |
| `corporate_client_id` | `uuid` | NOT NULL | `fk_co_attendance_order_participant_client (corporate_order_id, corporate_participant_id, corporate_client_id)` → `corporate_order_participant` (snapshot peserta, US-1908) |
| `status` | `text` | NOT NULL | `ck_co_attendance_status` `IN ('attended', 'absent')`; "Belum dicatat" = tidak ada baris |
| `source` | `text` | NOT NULL | `'partner'` atau `'backoffice'` (lihat `ck_co_attendance_source`) |
| `recorded_by` | `uuid` | NULL | `fk_co_attendance_recorded_by` → `account (id)`; wajib bila `source = 'backoffice'` |
| `partner_id` | `uuid` | NULL | `fk_co_attendance_partner_id` → `partner (id)`; wajib bila `source = 'partner'` |
| `previous_id` | `uuid` | NULL | baris yang digantikan (koreksi); `fk_co_attendance_previous (previous_id, corporate_order_id, corporate_participant_id)` → tabel ini `uq_co_attendance_id_order_participant (id, corporate_order_id, corporate_participant_id)` |
| `correlation_id` | `uuid` | NOT NULL | korelasi permintaan |

- `ck_co_attendance_source`: `(source = 'partner' AND partner_id IS NOT NULL AND recorded_by IS NULL) OR (source = 'backoffice' AND recorded_by IS NOT NULL AND partner_id IS NULL)`.
- Riwayat satu rantai lurus: `uq_co_attendance_previous UNIQUE NULLS NOT DISTINCT (previous_id, corporate_order_id, corporate_participant_id)` (satu baris pertama per peserta per pesanan dan satu pengganti per baris; pencatat bersamaan yang kalah mendapat 23505) dan `ck_co_attendance_not_self` (`previous_id IS NULL OR previous_id <> id`). Status berlaku = baris tanpa pengganti.
- Index: `ix_co_attendance_order_participant (corporate_order_id, corporate_participant_id)`. Tanpa index pelayan FK `recorded_by` dan `partner_id`.
- Penjaga `tg_co_attendance_guard` (BEFORE INSERT FOR EACH ROW, `app.fn_co_attendance_guard()`): status pesanan `scheduled` atau `completed` (`ck_co_attendance_order_status`); jadwal berlaku ada dan tanggal hari ini di zona jadwal ≥ tanggal `starts_at` jadwal berlaku (`ck_co_attendance_service_day`; revisi terakhir §22.3, atau jadwal awal §22.2 bila belum ada revisi, sejak migrasi `20261227450000`, §21; dibaca lewat `app.fn_co_effective_schedule` sejak `20261229300000`, TD-2817; tanpa baris juga ditolak, TD-2816); catatan `partner` hanya dari rekanan pelaksana `corporate_order.partner_id` (`ck_co_attendance_executing_partner`, ADR-014 butir 3).
- Pola rantai pengganti ini dipakai ulang `corporate_result_summary` (migrasi `20261225200000`).

## 23. Ringkasan hasil korporat mengikuti jadwal berlaku, jumlah status undangan hanya di halaman pertama, dan dasar index FK lama (migrasi `20261228500000_corporate_result_summary_effective_schedule.sql`, TD-2760, TD-2762, TD-2761)

Rincian kolom ada di DD A20 (`corporate_result_summary`, `corporate_order_schedule_change`) dan DD A18/A19 (`integration_outbox`); bagian ini hanya mencatat pola fisik.

- **TD-2760, penjaga ringkasan hasil memakai jadwal berlaku**: `app.fn_co_result_summary_guard` diganti `CREATE OR REPLACE FUNCTION` dengan pola yang sama dengan `fn_co_attendance_guard` (§21): jadwal berlaku = revisi terakhir `corporate_order_schedule_change` untuk pesanan dan perusahaan yang sama (lewat `uq_co_schedule_change_corporate_order_id_revision`, mundur satu baris), atau `corporate_order_schedule` bila belum pernah diubah (KEPUTUSAN-1791). Trigger `tg_co_result_summary_guard`, pemilik, SECURITY INVOKER, `search_path`, REVOKE PUBLIC, dan nama galat (`ck_co_result_summary_order_status` 409 3292, `ck_co_result_summary_service_day` 409 3293) tetap; tanpa perubahan tabel, hak, atau index. Gerbang aplikasi `corporate/order/result_summary.rs` sudah membaca jadwal berlaku lewat `order_gate`/`lock_order_gate` di `attendance.rs` (§21). Test: `db/test/tabel-app-a20-ringkasan.sql` (O4 dimajukan diterima, O5 dimundurkan ditolak) dan `tests/corporate_result_summary.rs::recording_follows_the_latest_schedule_revision_in_both_directions`. Sejak migrasi `20261229300000` (TD-2817) penjaga membaca jadwal berlaku lewat fungsi bersama `app.fn_co_effective_schedule` (§22.3), fungsi yang sama dengan gerbang aplikasi; perilaku tidak berubah. Pesanan Terjadwal tanpa jadwal awal dan tanpa revisi (TD-2816): penjaga menolak `ck_co_result_summary_service_day`, pencatatan Back Office 409 3293, HR tetap dapat membuka daftar; test `db/test/tabel-app-a20-ringkasan.sql` (O6) dan `tests/corporate_result_summary.rs::a_scheduled_order_without_any_schedule_rejects_summaries_at_the_gate_and_the_guard`.
- **Gerbang aplikasi basi pada ringkasan hasil (pola TD-2781): tanpa migrasi**. Sama dengan kehadiran (§21): `att::lock_order_gate` mengambil snapshot sebelum menunggu kunci `corporate_order_state`, jadi perubahan jadwal yang di-commit selama penantian hanya terlihat `fn_co_result_summary_guard`. Penolakan penjaga kini dijawab dengan kode gerbang yang sama: `ck_co_result_summary_service_day` → 409 3293, `ck_co_result_summary_order_status` → 409 3292 (`result_summary.rs::insert_error`); UQ rantai dan CHECK lain tetap 409 3005. Pencatatan ringkasan hanya lewat Back Office (tanpa jalur Partner Integration API). Test deterministik (transaksi eksplisit + `pg_blocking_pids`): `tests/corporate_result_summary.rs::a_schedule_postponed_while_the_recorder_waits_for_the_lock_stays_consistent_with_the_database_guard` (sejak §25: peserta Hadir diterima, peserta tanpa kehadiran ditolak).
- **TD-2762, jumlah status undangan hanya di halaman pertama**: kueri jumlah per status undangan tab Peserta bersifat O(peserta pesanan) (§21: 300–407 ms pada 100.000 peserta). `GET /v1/corporate/orders/{corporate_order_id}/participants` kini menghitungnya hanya bila tanpa `cursor`; halaman lanjutan tidak memuat `invitation_counts` (field opsional di OpenAPI) dan web korporat mempertahankan jumlah halaman pertama. Pergantian saringan selalu memuat ulang halaman pertama, jadi jumlah yang tampil tetap dari satu `now`. Halaman pertama tetap menjalankan dua kueri O(peserta) bila bersaring; penggabungan halaman + jumlah dalam satu kueri ditinjau lewat uji beban NFR-CAP-04 (§9.3) bila halaman pertama melampaui NFR-PERF-01. Tanpa perubahan skema.
- **TD-2761, dasar index FK yang salah rujuk di migrasi lama**: komentar `-- Pelayan FK ... (§4.9)` di `20261216100000_integration_gateway_outbound.sql` (`ix_integration_outbox_partner_id`), `20261217800000_corporate_order_schedule_change.sql` (`ix_co_schedule_change_created_by`), dan `20261220500000_corporate_order_number.sql` (`ix_co_number_created_by`) salah rujuk: §4.9 adalah templat kelas L. Migrasi yang sudah diterapkan tidak diubah (maju saja, ADR-019); dasar yang benar dicatat di sini:
  - `ix_integration_outbox_partner_id`: sah menurut §4.1 butir 4, karena DD (catatan implementasi US-1403 di `integration_outbox`) mencantumkan "index tambahan `ix (partner_id)` pelayan FK", dan `partner_id` bukan FK aktor.
  - `ix_co_schedule_change_created_by` dan `ix_co_number_created_by`: **pengecualian** §4.1 butir 4. Keduanya FK aktor ke `account` yang tidak tercantum di daftar index DD maupun §9.3; akun tidak pernah dihapus keras dan tidak ada role yang punya hak DELETE pada `account`, sehingga pemeriksaan FK sisi induk tidak pernah berjalan, dan tidak ada kueri aplikasi yang menyaring kolom ini. Biayanya kecil (satu baris per perubahan jadwal atau per pesanan), jadi index dibiarkan; migrasi baru tidak menjadikannya preseden dan tetap mengikuti §4.1 butir 4 (FK aktor tidak diindeks kecuali tercantum di DD atau §9.3).

## 24. Salinan beku data diri yang diajukan pada verifikasi identitas (migrasi `20261229700000_identity_verification_request_identity.sql`, temuan P-1, TD-2849)

Rincian kolom di DD A2.5a; bagian ini mencatat pola fisik.

- **Kelas MS, tabel terpisah**: `identity_verification_request` kelas T (trigger penolak UPDATE tingkat pernyataan, tanpa hak UPDATE pekerja privasi, T-06/T-07/T-08), jadi kolom berlabel `anonymize` di sana tidak dapat dianonimkan tanpa mengubah aturan kelas. Tabel `identity_verification_request_identity` kelas MS (§4.4) memberi `rs_app` S, I dan `rs_privacy_worker` S + UPDATE kolom Anonimkan, `anonymized_at`, `updated_at`, `updated_by`.
- **Integritas**: FK komposit `fk_ivr_identity_request_id_care_recipient_id (identity_verification_request_id, care_recipient_id)` ke `uq_identity_verification_request_id_care_recipient_id` (pola TD-08); UQ `uq_ivr_identity_identity_verification_request_id` (satu salinan per permintaan, juga pelayan join dari permintaan efektif). Tanpa index tambahan: semua pembacaan masuk lewat ID permintaan.
- **Penulisan**: satu fungsi repo (`profile::repo::insert_request`) menyisipkan permintaan lalu `INSERT ... SELECT` dari baris `care_recipient` yang sama di transaksi yang sama; baris tersisip selain satu = galat (transaksi batal).
- **Tanpa backfill**: permintaan sebelum migrasi tidak punya salinan dan dibaca sebagai belum terverifikasi oleh pembaca lintas modul (gagal-tertutup); data pra-rilis hanya demo/uji.
- **Kunci (§11.3)**: CREATE TABLE baru; FK mengambil SHARE ROW EXCLUSIVE sesaat pada `identity_verification_request` dan `account`.

## 25. Peserta yang sudah Hadir diproses sebelum hari jadwal yang diundur (migrasi `20261231500000_corporate_attended_before_postponed_day.sql`, TD-2781 butir (c), KEPUTUSAN-4006)

`[USER]` Keputusan owner 2027-01-01: jadwal pelaksanaan korporat tetap boleh diubah sesudah sebagian peserta tercatat Hadir (KEPUTUSAN-4006), dan peserta yang SUDAH tercatat Hadir langsung diproses tanpa menunggu tanggal jadwal baru. Rincian kolom ada di DD A20; bagian ini hanya mencatat pola fisik.

- **Arti "sudah tercatat Hadir"**: baris `corporate_order_attendance` berlaku (tanpa pengganti) berstatus `attended` untuk peserta, pesanan, dan perusahaan yang sama (tenant, ADR-028). Baris Hadir yang sudah digantikan, baris `absent`, dan peserta tanpa baris tidak dihitung.
- **`app.fn_co_attendance_guard`** (CREATE OR REPLACE, isi disalin utuh dari `20261229300000`): sebelum hari layanan jadwal berlaku, sisipan diterima hanya bila `previous_id` menunjuk baris `attended` milik pesanan, peserta, dan perusahaan yang sama. Pengganti baris yang sudah digantikan tetap ditolak `uq_co_attendance_previous` (23505), jadi hanya baris berlaku yang dapat dikoreksi. Baris pertama dan pengganti baris `absent` tetap `ck_co_attendance_service_day` (409 3291).
- **`app.fn_co_result_summary_guard`** (CREATE OR REPLACE, isi disalin utuh dari `20261229300000`): sebelum hari layanan jadwal berlaku, sisipan diterima hanya bila peserta punya kehadiran berlaku `attended` di pesanan dan perusahaan yang sama; selain itu tetap `ck_co_result_summary_service_day` (409 3293).
- Pesanan tanpa jadwal (TD-2816) tetap ditolak tanpa pengecualian. Pemeriksaan status pesanan, rekanan pelaksana, nama constraint, pesan, trigger, pemilik, SECURITY INVOKER, `search_path`, dan REVOKE PUBLIC tidak berubah. Tanpa perubahan tabel, hak, atau index; pembacaan memakai `ix_co_attendance_order_participant`, `uq_co_attendance_previous`, dan `pk_corporate_order_attendance`.
- **Gerbang aplikasi** (`attendance.rs::check_recordable`, `result_summary.rs::check_recordable`): syarat yang sama per permintaan, dinilai di bawah kunci proyeksi pesanan (`lock_order_gate`) yang juga diambil perubahan jadwal; permintaan yang memuat peserta lain ditolak seluruhnya (3291/3293). Dengan gerbang basi saat perubahan jadwal di-commit selama penantian kunci (§21, §23), penjaga database menilai jadwal baru dengan syarat yang sama, jadi hasilnya konsisten. Catatan §21 tentang write skew tetap: penjaga perubahan jadwal tidak memeriksa kehadiran, sehingga `PERFORM ... FOR UPDATE` di penjaga tidak diperlukan (KEPUTUSAN-3940). Penjaga ringkasan kini membaca kehadiran berlaku; sisipan langsung tanpa kunci aplikasi yang bersamaan dengan koreksi kehadiran tidak lebih lemah dari sebelumnya (sebelumnya penjaga tidak membaca kehadiran sama sekali; syarat Hadir KEPUTUSAN-2813 ditegakkan aplikasi di bawah kunci).
- **Test**: `db/test/tabel-app-a20-kehadiran.sql` dan `db/test/tabel-app-a20-ringkasan.sql` (O5 diundur: koreksi baris berlaku Hadir diterima, baris digantikan 23505, baris Hadir peserta lain, perusahaan lain, dan baris berlaku Tidak hadir ditolak; ringkasan peserta Hadir diterima, Hadir yang dikoreksi Tidak hadir dan perusahaan lain ditolak), `tests/corporate_attendance.rs::a_schedule_changed_after_partial_attendance_keeps_the_recorded_attendance` (Back Office, Partner Integration API, balapan kunci), `tests/corporate_result_summary.rs::recording_follows_the_latest_schedule_revision_in_both_directions` dan `::a_schedule_postponed_while_the_recorder_waits_for_the_lock_stays_consistent_with_the_database_guard`.
- **Kunci (§11.3)**: CREATE OR REPLACE FUNCTION saja.

## 26. Swafoto memegang KTP pada dokumen identitas (migrasi `20270102200000_identity_document_selfie.sql`, KEPUTUSAN-4007)

`[USER]` KEPUTUSAN-4007: akun pasien yang terhubung ke perusahaan wajib verifikasi identitas dengan swafoto memegang KTP. Rincian kolom di DD A2.4; bagian ini mencatat pola fisik.

- **Kolom, bukan tabel**: `identity_document.selfie_file_id uuid NULL` FK ke `stored_file`. Swafoto melekat pada dokumen KTP yang sama (satu pengajuan = satu dokumen = satu wadah `identity_document`), sehingga permintaan verifikasi ulang karena ubah profil atau koreksi Petugas PDP, yang merujuk dokumen yang sama, membawa swafoto tanpa unggah ulang. Tabel kelas M: hak `rs_app` S, I, U di tingkat tabel sudah mencakup kolom baru; pekerja privasi tidak mendapat hak (berkas dimusnahkan bersama wadah, bukan ditimpa).
- **Integritas**: `fk_identity_document_selfie_file_id`; `ck_identity_document_selfie_ktp_only` (swafoto hanya untuk dokumen KTP dan bukan berkas foto KTP yang sama). Kategori `ktp_selfie` dan bucket divalidasi aplikasi (`UploadPurpose::KtpSelfie`), seperti `file_id`.
- **Tanpa index**: tidak ada kueri yang mencari dokumen menurut swafoto; `stored_file` tidak pernah dihapus keras (preseden `file_id`).
- **Pembaca**: `profile::repo::verified_identities` (flag `selfie_verified` untuk gerbang korporat), `identity_status` (`selfie_included`), `verification_detail` (`has_selfie`), `decision_target` (URL swafoto Verifikator).
- **Tanpa backfill**: dokumen lama NULL; gerbang rilis korporat membacanya sebagai belum terverifikasi (gagal-tertutup).
- **Kunci (§11.3)**: ADD COLUMN nullable tanpa default (katalog saja); FK dan CHECK `NOT VALID` lalu `VALIDATE` terpisah.
- **Test**: `db/test/tabel-app-a2.sql` (definisi FK/CHECK; NEG swafoto pada KK, sama dengan foto KTP, berkas tidak ada, pekerja privasi; swafoto berkas lain diterima).
