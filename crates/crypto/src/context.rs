//! Registri konteks enkripsi, jenis wadah, dan sistem (skema fisik §7.1 AAD bidang 2–3, DD §0.7).
//!
//! Konteks enkripsi adalah pengenal **logis** kolom terenkripsi (misalnya `identity_document.nik_enc`),
//! bukan nama fisik dari katalog, sehingga penggantian nama tabel lewat expand/contract tidak merusak
//! dekripsi. Konteks hanya dapat diambil dari registri ini (field privat), dan setiap konteks terikat
//! ke satu jenis wadah DEK; pemakaian DEK wadah lain ditolak (coding-standards §5.5).

use std::fmt;

/// Sistem pemilik data (AAD bidang 3). Kunci dan DEK tidak pernah dipakai lintas sistem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum System {
    /// Ruang Sehat (`rs`).
    RuangSehat,
    /// RME minimalis (`rme`).
    Rme,
}

impl System {
    /// Kode ASCII yang masuk AAD.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RuangSehat => "rs",
            Self::Rme => "rme",
        }
    }
}

/// Jenis wadah DEK database aplikasi Ruang Sehat: nilai `data_key.container_type` (DD §0.7, A19.7;
/// CHECK `ck_data_key_container_type` di migrasi F1-T17). Wadah RME ditambahkan bersama task RME.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContainerType {
    /// Percakapan satu sesi konsultasi.
    ConsultationChat,
    /// Dokumentasi klinis satu sesi konsultasi.
    ConsultationClinical,
    /// Satu hasil lab (semua versinya).
    LabResult,
    /// Satu dokumen identitas.
    IdentityDocument,
    /// Satu klaim.
    Claim,
    /// Satu klien integrasi rekanan.
    IntegrationClient,
    /// Satu rekening rekanan.
    PartnerBankAccount,
    /// Satu tiket keluhan.
    ComplaintTicket,
    /// Satu permintaan hak subjek data.
    DataSubjectRequest,
    /// Satu entitas induk riwayat status tanpa wadah sendiri.
    StatusNote,
    /// Satu permintaan pemulihan akses HR korporat (ADR-032 butir 12; KEPUTUSAN-903).
    CorporateAccessRecovery,
    /// Satu catatan penyelesaian kasus khusus pembayaran korporat (US-1925 AC1; DD A22, §16.1 5B).
    ManualSettlementNote,
    /// Satu pengajuan penutupan manual pesanan korporat (US-1925 AC5; DD A22, §16.1 5B).
    OrderManualClosure,
    /// Satu kesimpulan kelaikan peserta pesanan korporat (US-1914; ADR-028 butir 4, KEPUTUSAN-258).
    CorporateResultSummary,
}

impl ContainerType {
    /// Semua nilai, urut sesuai CHECK di migrasi.
    pub const ALL: [Self; 14] = [
        Self::ConsultationChat,
        Self::ConsultationClinical,
        Self::LabResult,
        Self::IdentityDocument,
        Self::Claim,
        Self::IntegrationClient,
        Self::PartnerBankAccount,
        Self::ComplaintTicket,
        Self::DataSubjectRequest,
        Self::StatusNote,
        Self::CorporateAccessRecovery,
        Self::ManualSettlementNote,
        Self::OrderManualClosure,
        Self::CorporateResultSummary,
    ];

    /// Nilai teks di kolom `data_key.container_type`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ConsultationChat => "consultation_chat",
            Self::ConsultationClinical => "consultation_clinical",
            Self::LabResult => "lab_result",
            Self::IdentityDocument => "identity_document",
            Self::Claim => "claim",
            Self::IntegrationClient => "integration_client",
            Self::PartnerBankAccount => "partner_bank_account",
            Self::ComplaintTicket => "complaint_ticket",
            Self::DataSubjectRequest => "data_subject_request",
            Self::StatusNote => "status_note",
            Self::CorporateAccessRecovery => "corporate_access_recovery",
            Self::ManualSettlementNote => "manual_settlement_note",
            Self::OrderManualClosure => "order_manual_closure",
            Self::CorporateResultSummary => "corporate_result_summary",
        }
    }

    /// Mengurai nilai teks kolom; nilai di luar daftar menghasilkan `None`.
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == value)
    }
}

impl fmt::Display for ContainerType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Konteks enkripsi satu kolom `_enc` (AAD bidang 2) beserta jenis wadah DEK yang sah untuknya.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EncryptionContext {
    id: &'static str,
    container_type: ContainerType,
}

impl EncryptionContext {
    /// `identity_document.nik_enc`: NIK di dokumen identitas, wadah `identity_document` (DD §0.7, A2.4).
    pub const IDENTITY_DOCUMENT_NIK: Self = Self {
        id: "identity_document.nik_enc",
        container_type: ContainerType::IdentityDocument,
    };

    /// `identity_verification_request_status_event.note_enc`: catatan riwayat status permintaan
    /// verifikasi, wadah `status_note` (DD §0.7; migrasi F1-T18).
    pub const IDENTITY_VERIFICATION_REQUEST_STATUS_EVENT_NOTE: Self = Self {
        id: "identity_verification_request_status_event.note_enc",
        container_type: ContainerType::StatusNote,
    };

    /// `order_status_event.note_enc`: keterangan teks bebas riwayat status pesanan pasien (misalnya alasan pembatalan),
    /// wadah `status_note` satu pesanan (`container_id` = `patient_order.id`, AAD = ID baris event; DD §0.7, A8.2).
    /// Dibuka untuk salinan data pribadi pasien (US-1604, TD-2361).
    pub const ORDER_STATUS_EVENT_NOTE: Self = Self {
        id: "order_status_event.note_enc",
        container_type: ContainerType::StatusNote,
    };

    /// `complaint_ticket_message.body_enc`: teks pesan tiket keluhan (dapat memuat data kesehatan yang
    /// ditulis pasien), wadah `complaint_ticket` (DD §0.7, A16.4; KEPUTUSAN-43; migrasi US-1103).
    pub const COMPLAINT_TICKET_MESSAGE_BODY: Self = Self {
        id: "complaint_ticket_message.body_enc",
        container_type: ContainerType::ComplaintTicket,
    };

    /// `corporate_access_recovery_request.requester_name_enc`: nama yang diketik pemohon pemulihan akses
    /// HR, wadah `corporate_access_recovery` (ADR-032 butir 12; KEPUTUSAN-903; A32-T13).
    pub const CAR_REQUEST_REQUESTER_NAME: Self = Self {
        id: "corporate_access_recovery_request.requester_name_enc",
        container_type: ContainerType::CorporateAccessRecovery,
    };

    /// `corporate_access_recovery_request.note_enc`: keterangan pemohon pemulihan akses HR.
    pub const CAR_REQUEST_NOTE: Self = Self {
        id: "corporate_access_recovery_request.note_enc",
        container_type: ContainerType::CorporateAccessRecovery,
    };

    /// `corporate_access_recovery_request_status_event.note_enc`: catatan riwayat status permintaan
    /// pemulihan (alasan penolakan, pembatalan, penutupan).
    pub const CAR_STATUS_EVENT_NOTE: Self = Self {
        id: "corporate_access_recovery_request_status_event.note_enc",
        container_type: ContainerType::CorporateAccessRecovery,
    };

    /// `corporate_access_recovery_verification.contact_name_enc`: nama penerima telepon balik ke nomor
    /// kantor (J3, KEPUTUSAN-918).
    pub const CAR_VERIFICATION_CONTACT_NAME: Self = Self {
        id: "corporate_access_recovery_verification.contact_name_enc",
        container_type: ContainerType::CorporateAccessRecovery,
    };

    /// `corporate_access_recovery_verification.note_enc`: catatan verifikasi Layanan Pelanggan.
    pub const CAR_VERIFICATION_NOTE: Self = Self {
        id: "corporate_access_recovery_verification.note_enc",
        container_type: ContainerType::CorporateAccessRecovery,
    };

    /// `partner_bank_account.account_number_enc`: nomor rekening settlement klinik, wadah `partner_bank_account`
    /// (DD §0.7, A5.4; CR-057 Paket 1, US-1923). Hanya 4 digit terakhir yang disimpan terbuka.
    pub const PARTNER_BANK_ACCOUNT_NUMBER: Self = Self {
        id: "partner_bank_account.account_number_enc",
        container_type: ContainerType::PartnerBankAccount,
    };

    /// `data_subject_request.detail_enc`: keterangan bebas pemohon hak subjek data (PII; dapat memuat data
    /// kesehatan), wadah `data_subject_request` (DD §0.7, A17.1; KEPUTUSAN-43; US-1602).
    pub const DATA_SUBJECT_REQUEST_DETAIL: Self = Self {
        id: "data_subject_request.detail_enc",
        container_type: ContainerType::DataSubjectRequest,
    };

    /// `data_subject_request_response.response_enc`: tanggapan tertulis Petugas PDP kepada pemohon (PII), wadah
    /// `data_subject_request` yang sama dengan keterangan pemohon (DD A17.4; US-1603 AC3, AC7).
    pub const DATA_SUBJECT_REQUEST_RESPONSE: Self = Self {
        id: "data_subject_request_response.response_enc",
        container_type: ContainerType::DataSubjectRequest,
    };

    /// `integration_client.webhook_signing_secret_enc`: rahasia HMAC-SHA256 per rekanan untuk menandatangani webhook
    /// dan panggilan sinkron keluar, wadah `integration_client` (DD A18.1, ADR-014 butir 3; US-1403).
    pub const INTEGRATION_CLIENT_WEBHOOK_SIGNING_SECRET: Self = Self {
        id: "integration_client.webhook_signing_secret_enc",
        container_type: ContainerType::IntegrationClient,
    };

    /// `b2b_manual_settlement_note.summary_enc`: ringkasan penyelesaian kasus khusus di luar aplikasi yang ditulis Keuangan
    /// (teks bebas, dapat memuat nama orang), wadah `manual_settlement_note` (DD A22; US-1925 AC1).
    pub const MANUAL_SETTLEMENT_NOTE_SUMMARY: Self = Self {
        id: "b2b_manual_settlement_note.summary_enc",
        container_type: ContainerType::ManualSettlementNote,
    };

    /// `corporate_order_manual_closure.reason_enc`: alasan internal Keuangan menutup pesanan secara manual (teks bebas,
    /// dapat memuat nama orang; HR tidak melihatnya), wadah `order_manual_closure` (DD A22; US-1925 AC5, AC9).
    pub const ORDER_MANUAL_CLOSURE_REASON: Self = Self {
        id: "corporate_order_manual_closure.reason_enc",
        container_type: ContainerType::OrderManualClosure,
    };

    /// `corporate_result_summary.summary_enc`: kode kesimpulan kelaikan peserta (data kesehatan) yang dibagikan ke HR
    /// hanya dengan persetujuan peserta, wadah `corporate_result_summary` (DD A22; US-1914; ADR-028 butir 4).
    pub const CORPORATE_RESULT_SUMMARY: Self = Self {
        id: "corporate_result_summary.summary_enc",
        container_type: ContainerType::CorporateResultSummary,
    };

    /// `lab_result_version.correction_reason_enc`: alasan koreksi hasil lab dari lab rekanan (teks bebas, dapat memuat
    /// data kesehatan), wadah `lab_result` (DD §0.7, A10.8; US-901 AC3).
    pub const LAB_RESULT_VERSION_CORRECTION_REASON: Self = Self {
        id: "lab_result_version.correction_reason_enc",
        container_type: ContainerType::LabResult,
    };

    /// `lab_result_version.payload_enc`: nilai hasil lab terstruktur (data kesehatan), wadah `lab_result` (DD §0.7,
    /// A10.8; US-901 AC1). Kolomnya dibuat di US-901 slice 1; diisi di slice nilai terstruktur.
    pub const LAB_RESULT_VERSION_PAYLOAD: Self = Self {
        id: "lab_result_version.payload_enc",
        container_type: ContainerType::LabResult,
    };

    /// `consultation_session.chief_complaint_enc`: keluhan awal yang ditulis pasien saat memesan konsultasi (data
    /// kesehatan), wadah `consultation_chat` sesi itu (DD A9.1; US-304 AC1; ADR-038 butir 5).
    pub const CONSULTATION_SESSION_CHIEF_COMPLAINT: Self = Self {
        id: "consultation_session.chief_complaint_enc",
        container_type: ContainerType::ConsultationChat,
    };

    /// `partner_obligation_reversal_request.reason_enc`: alasan Keuangan mengajukan pembalikan kewajiban rekanan yang sudah
    /// Selesai (teks bebas, dapat memuat nama orang), wadah `status_note` satu pengajuan (`container_id` = ID pengajuan,
    /// AAD = ID pengajuan; DD §0.7; keputusan owner P1 2026-12-28, TD-2740).
    pub const PARTNER_OBLIGATION_REVERSAL_REQUEST_REASON: Self = Self {
        id: "partner_obligation_reversal_request.reason_enc",
        container_type: ContainerType::StatusNote,
    };
    /// `claim.description_enc`: alasan klaim refund yang ditulis pasien (dapat memuat data kesehatan), wadah `claim` satu
    /// klaim (`container_id` = `claim.id`, AAD = ID klaim; DD A14.6, ADR-013 §3; US-807 AC1).
    pub const CLAIM_DESCRIPTION: Self = Self {
        id: "claim.description_enc",
        container_type: ContainerType::Claim,
    };
    /// `claim_status_event.note_enc`: keterangan penolakan klaim refund yang ditulis Layanan Pelanggan atau Super Admin
    /// dan dibaca pasien (dapat memuat data kesehatan), wadah `claim` yang sama dengan alasan klaim (`container_id` =
    /// `claim.id`, AAD = ID klaim: satu penolakan per klaim karena keputusan final; DD A14.7, US-807 AC4).
    pub const CLAIM_STATUS_EVENT_NOTE: Self = Self {
        id: "claim_status_event.note_enc",
        container_type: ContainerType::Claim,
    };

    /// Seluruh registri. Kolom `_enc` baru wajib ditambahkan di sini pada task yang membuat kolomnya.
    pub const ALL: &'static [Self] = &[
        Self::IDENTITY_DOCUMENT_NIK,
        Self::IDENTITY_VERIFICATION_REQUEST_STATUS_EVENT_NOTE,
        Self::ORDER_STATUS_EVENT_NOTE,
        Self::COMPLAINT_TICKET_MESSAGE_BODY,
        Self::CAR_REQUEST_REQUESTER_NAME,
        Self::CAR_REQUEST_NOTE,
        Self::CAR_STATUS_EVENT_NOTE,
        Self::CAR_VERIFICATION_CONTACT_NAME,
        Self::CAR_VERIFICATION_NOTE,
        Self::PARTNER_BANK_ACCOUNT_NUMBER,
        Self::DATA_SUBJECT_REQUEST_DETAIL,
        Self::DATA_SUBJECT_REQUEST_RESPONSE,
        Self::INTEGRATION_CLIENT_WEBHOOK_SIGNING_SECRET,
        Self::MANUAL_SETTLEMENT_NOTE_SUMMARY,
        Self::ORDER_MANUAL_CLOSURE_REASON,
        Self::CORPORATE_RESULT_SUMMARY,
        Self::LAB_RESULT_VERSION_CORRECTION_REASON,
        Self::LAB_RESULT_VERSION_PAYLOAD,
        Self::CONSULTATION_SESSION_CHIEF_COMPLAINT,
        Self::PARTNER_OBLIGATION_REVERSAL_REQUEST_REASON,
        Self::CLAIM_DESCRIPTION,
        Self::CLAIM_STATUS_EVENT_NOTE,
    ];

    /// Pengenal logis kolom.
    pub const fn id(self) -> &'static str {
        self.id
    }

    /// Jenis wadah DEK yang sah untuk kolom ini.
    pub const fn container_type(self) -> ContainerType {
        self.container_type
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::Path;

    #[test]
    fn container_type_round_trips_and_rejects_unknown() {
        for c in ContainerType::ALL {
            assert_eq!(ContainerType::parse(c.as_str()), Some(c));
        }
        assert_eq!(ContainerType::parse("rme_visit"), None);
        assert_eq!(ContainerType::parse("Identity_Document"), None);
        assert_eq!(ContainerType::parse(""), None);
    }

    #[test]
    fn container_types_match_data_key_check_in_migration() {
        // Mencegah drift: daftar enum harus sama persis dengan CHECK ck_data_key_container_type yang
        // terakhir ditetapkan (berkas migrasi app berversi tertinggi yang memuatnya; perluasan §11.3).
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../db/migrations/app");
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "sql"))
            .collect();
        files.sort();
        let marker = "CONSTRAINT ck_data_key_container_type CHECK (container_type IN";
        let sql = files
            .iter()
            .rev()
            .map(|p| std::fs::read_to_string(p).unwrap())
            .find(|sql| sql.contains(marker))
            .unwrap();
        let start = sql.find(marker).unwrap();
        let rest = &sql[start..];
        let open = rest.find("container_type IN").unwrap() + "container_type IN".len();
        let close = rest.find("))").unwrap();
        let listed: Vec<String> = rest[open..close]
            .split(',')
            .map(|s| {
                s.trim()
                    .trim_start_matches('(')
                    .trim()
                    .trim_matches('\'')
                    .to_string()
            })
            .collect();
        let ours: Vec<String> = ContainerType::ALL
            .iter()
            .map(|c| c.as_str().to_string())
            .collect();
        assert_eq!(listed, ours);
    }

    #[test]
    fn registry_ids_are_unique_logical_enc_columns() {
        let mut seen = HashSet::new();
        for c in EncryptionContext::ALL {
            assert!(seen.insert(c.id()), "konteks ganda: {}", c.id());
            let (table, column) = c.id().split_once('.').unwrap();
            assert!(!table.is_empty());
            assert!(column.ends_with("_enc"), "{}", c.id());
            assert!(
                c.id().bytes().all(|b| b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || b == b'_'
                    || b == b'.')
            );
            assert!(c.id().len() <= usize::from(u16::MAX));
        }
    }

    #[test]
    fn registry_columns_exist_as_bytea_in_app_migrations() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../db/migrations/app");
        let mut sql = String::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let p = entry.unwrap().path();
            if p.extension().is_some_and(|e| e == "sql") {
                sql.push_str(&std::fs::read_to_string(p).unwrap());
            }
        }
        for c in EncryptionContext::ALL {
            let (table, column) = c.id().split_once('.').unwrap();
            let head = format!("CREATE TABLE app.{table} (");
            let start = sql
                .find(&head)
                .unwrap_or_else(|| panic!("tabel {table} tidak ada di migrasi"));
            let block = &sql[start..start + sql[start..].find("\n);").unwrap()];
            let found = block.lines().any(|l| {
                let mut parts = l.split_whitespace();
                parts.next() == Some(column) && parts.next() == Some("bytea")
            });
            assert!(found, "kolom {} bukan bytea di tabel {table}", column);
        }
    }

    #[test]
    fn system_codes_are_distinct() {
        assert_eq!(System::RuangSehat.as_str(), "rs");
        assert_eq!(System::Rme.as_str(), "rme");
    }
}
