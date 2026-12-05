"use client";

import { Alert, Badge } from "@rs/ui";
import { useId, type ReactNode } from "react";
import {
  LABEL_HASIL,
  LABEL_JALUR,
  LABEL_JAWABAN_REKAN,
  LABEL_STATUS,
  NADA_STATUS,
  TEKS,
  labelAlasanPemulihan,
  labelAlasanRiwayat,
  labelKanal,
  teksJ3Mulai,
  type DetailPemulihan as Detail,
} from "../../lib/pemulihan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";

export interface DetailPemulihanProps {
  readonly detail: Detail;
  /** Aksi per sub-peran dan status (P8b, P9); dirender di bawah isi detail. */
  readonly children?: ReactNode;
}

/**
 * Isi detail permintaan pemulihan akses HR (rancangan §3.4, wireframe C15-1). Data hanya dari respons detail yang
 * diambil saat staf memilih baris (K-13). Isian pemohon selalu teks biasa di kotak berlabel "belum diverifikasi"
 * (R2.5); jawaban rekan tanpa identitas rekan; nomor kantor hanya bila ada di respons (hanya Layanan Pelanggan).
 */
export function DetailPemulihan({ detail: d, children }: DetailPemulihanProps) {
  const id = useId();
  const isian = d.unverified_requester_input;
  const namaIsian = isian.name ?? null;
  const dimusnahkan = namaIsian === null;
  const catatanIsian = dimusnahkan ? TEKS.dimusnahkan : (isian.note ?? "-");
  const nomorKantor = typeof d.office_phone === "string" && d.office_phone !== "" ? d.office_phone : null;
  return (
    <>
      <div className="bo-judul-baris">
        <h2>Permintaan {d.request_id}</h2>
        <Badge tone={NADA_STATUS[d.status]}>{LABEL_STATUS[d.status]}</Badge>
      </div>
      <p className="bo-bantu">{TEKS.auditDetail}</p>
      <dl className="bo-dl">
        <dt>ID</dt>
        <dd>{d.request_id}</dd>
        <dt>Kanal</dt>
        <dd>{labelKanal(d.channel)}</dd>
        <dt>Alasan</dt>
        <dd>{labelAlasanPemulihan(d.reason_code)}</dd>
        <dt>Dibuat</dt>
        <dd>{formatWib(d.created_at)}</dd>
        {typeof d.approved_at === "string" ? (
          <>
            <dt>Disetujui</dt>
            <dd>{formatWib(d.approved_at)}</dd>
          </>
        ) : null}
      </dl>

      <h3>Akun HR</h3>
      <dl className="bo-dl">
        <dt>Akun</dt>
        <dd>{d.account_display}</dd>
        <dt>Email</dt>
        <dd>{d.account_email_masked}</dd>
        <dt>Perusahaan</dt>
        <dd>{d.corporate_legal_name}</dd>
        <dt>HR aktif lain</dt>
        <dd>{d.other_active_hr}</dd>
        <dt>Pemohon adalah pendaftar perusahaan</dt>
        <dd>{d.requester_is_registrant ? "Ya" : "Tidak"}</dd>
      </dl>
      {d.recorded_by_me ? <Badge tone="neutral">{TEKS.dicatatOlehAnda}</Badge> : null}

      <div role="group" aria-labelledby={`${id}-isian`} className="bo-isian-pemohon">
        <h3 id={`${id}-isian`}>{TEKS.isianPemohon}</h3>
        <dl className="bo-dl">
          <dt>Nama</dt>
          <dd>{namaIsian ?? TEKS.dimusnahkan}</dd>
          <dt>Keterangan</dt>
          <dd>{catatanIsian}</dd>
        </dl>
      </div>

      <h3>J1</h3>
      {d.peer_responses.length === 0 ? (
        <p className="bo-bantu">Belum ada jawaban rekan.</p>
      ) : (
        <ul className="bo-daftar">
          {d.peer_responses.map((p) => (
            <li key={p.peer_response_id}>
              {LABEL_JAWABAN_REKAN[p.response] ?? p.response} · {formatWib(p.created_at)} · ID {p.peer_response_id}
            </li>
          ))}
        </ul>
      )}

      <h3>J3</h3>
      <p>{teksJ3Mulai(formatWib(d.j3_available_at))}</p>
      {d.office_phone_recently_changed ? <Alert variant="warning" title={TEKS.nomorKantorBaruDiubah} /> : null}
      {d.requester_is_registrant ? null : <Alert variant="info" title={TEKS.bukanPendaftar} />}
      {nomorKantor === null ? null : (
        <dl className="bo-dl">
          <dt>Nomor kantor dari berkas</dt>
          <dd>{nomorKantor}</dd>
        </dl>
      )}

      {d.verifications.length === 0 ? null : (
        <>
          <h3>Verifikasi tercatat</h3>
          <ul className="bo-daftar">
            {d.verifications.map((v) => (
              <li key={v.verification_id}>
                {LABEL_JALUR[v.route] ?? v.route} · {LABEL_HASIL[v.outcome] ?? v.outcome} · {formatWib(v.created_at)}
                {typeof v.contact_name === "string" ? ` · Penerima telepon balik: ${v.contact_name}` : null}
                {v.bound ? " · dasar status" : null}
                {v.verified_by_me ? " · oleh Anda" : null}
                {typeof v.note === "string" && v.note !== "" ? (
                  <>
                    <br />
                    <span className="bo-bantu">Catatan: {v.note}</span>
                  </>
                ) : null}
              </li>
            ))}
          </ul>
        </>
      )}

      <h3>Riwayat status</h3>
      <ol className="bo-daftar">
        {d.history.map((r) => (
          <li key={r.version}>
            {LABEL_STATUS[r.to_status]} · {formatWib(r.created_at)}
            {typeof r.reason_code === "string" && r.reason_code !== "" ? ` · ${labelAlasanRiwayat(r.reason_code)}` : null}
          </li>
        ))}
      </ol>
      {children}
    </>
  );
}
