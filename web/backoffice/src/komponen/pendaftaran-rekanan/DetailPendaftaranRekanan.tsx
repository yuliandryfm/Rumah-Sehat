"use client";

import { Alert, Badge, Button, Card, Dialog, Icon } from "@rs/ui";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { buatKlienPendaftaranRekanan, type DetailPendaftaran, type Gagal, type KlienPendaftaranRekanan } from "../../lib/pendaftaran-rekanan/klien.ts";
import {
  BATAS,
  formatTanggal,
  labelIntegrasi,
  labelJenis,
  labelSumber,
  labelZona,
  statusDokumen,
  statusRekanan,
} from "../../lib/pendaftaran-rekanan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";
import { SyaratTampil } from "./SyaratTampil.tsx";

export interface DetailPendaftaranRekananProps {
  readonly csrfToken: string;
  readonly partnerId: string;
  /** Baru saja didaftarkan (dari `?baru=1`): tampilkan konfirmasi. */
  readonly baru?: boolean;
  /** Hanya untuk test. */
  readonly klien?: KlienPendaftaranRekanan;
}

const LABEL_LAYANAN: Readonly<Record<string, string>> = { clinic: "Klinik", lab: "Laboratorium", outlet: "Outlet" };

/**
 * Detail pendaftaran rekanan (US-205 AC1/AC2): data rekanan, layanan, dokumen izin (dibuka lewat URL bertanda tangan
 * berumur pendek, ADR-018; setiap pembukaan tercatat di audit), tiga syarat tampil, dan ringkasan rekening (4 digit
 * terakhir saja). Pendaftaran yang masih Menunggu verifikasi dapat dihapus dengan alasan (soft delete, ADR-003).
 */
export function DetailPendaftaranRekanan({ csrfToken, partnerId, baru = false, klien }: DetailPendaftaranRekananProps) {
  const api = useMemo(() => klien ?? buatKlienPendaftaranRekanan(csrfToken), [klien, csrfToken]);
  const router = useRouter();
  const idAlasan = useId();
  const [d, setD] = useState<DetailPendaftaran | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [galatDok, setGalatDok] = useState<Gagal | null>(null);
  const [hapusBuka, setHapusBuka] = useState(false);
  const [alasan, setAlasan] = useState("");
  const [galatAlasan, setGalatAlasan] = useState<string | null>(null);
  const [galatHapus, setGalatHapus] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);

  const muat = useCallback(async () => {
    const h = await api.detail(partnerId);
    if (h.ok) setD(h.data);
    else setGalat(h);
  }, [api, partnerId]);
  useEffect(() => {
    void muat();
  }, [muat]);

  const bukaDokumen = async (id: string) => {
    setGalatDok(null);
    const h = await api.bukaDokumen(id);
    if (h.ok) window.open(h.data.url, "_blank", "noopener,noreferrer");
    else setGalatDok(h);
  };

  const hapus = async () => {
    if (sibuk) return;
    const a = alasan.trim();
    if (a === "") {
      setGalatAlasan("Tulis alasan penghapusan.");
      return;
    }
    setSibuk(true);
    setGalatHapus(null);
    const h = await api.hapus(partnerId, a);
    setSibuk(false);
    if (h.ok) {
      setHapusBuka(false);
      router.push("/pendaftaran-rekanan");
      return;
    }
    const isianAlasan = h.isian.find((e) => e.field === "delete_reason");
    if (isianAlasan !== undefined) setGalatAlasan(isianAlasan.message);
    else setGalatHapus(h);
  };

  const remah = (
    <Link href="/pendaftaran-rekanan" prefetch={false}>
      Pendaftaran rekanan
    </Link>
  );

  if (d === null) {
    return (
      <Halaman judul="Detail rekanan" remah={remah}>
        {galat === null ? (
          <Card loading aria-label="Memuat rekanan" />
        ) : (
          <Alert variant="danger" title="Rekanan gagal dimuat">
            {galat.pesan}
          </Alert>
        )}
      </Halaman>
    );
  }

  const p = d;
  const outlet = p.capabilities.includes("outlet") && p.partner_type === "clinic";
  const st = statusRekanan(p.lifecycle_status);
  const bolehHapus = p.lifecycle_status === "pending_verification";

  return (
    <Halaman
      judul={p.display_name}
      remah={remah}
      sub={
        <>
          <Badge tone={st.tone}>{st.label}</Badge>
          <span>{outlet ? `${labelJenis(p.partner_type)} + outlet` : labelJenis(p.partner_type)}</span>
        </>
      }
      bantu={`Didaftarkan ${formatWib(p.registered_at)}.`}
    >
      {baru ? (
        <Alert variant="success" title="Rekanan terdaftar">
          Status Menunggu verifikasi. Langkah berikutnya: periksa dokumen izin, atur margin, dan aktifkan integrasi. Rekening penerima dimasukkan Keuangan.
        </Alert>
      ) : null}

      <section className="bo-bagian" aria-labelledby="det-syarat">
        <h2 id="det-syarat">Syarat tampil untuk pasien</h2>
        <p className="bo-bantu">Rekanan baru tampil di aplikasi pasien setelah ketiga syarat terpenuhi.</p>
        <SyaratTampil
          gaya="lengkap"
          dokumen={p.conditions.documents_approved}
          margin={p.conditions.margin_configured}
          integrasi={p.conditions.integration_active}
        />
      </section>

      <section className="bo-bagian" aria-labelledby="det-data">
        <h2 id="det-data">Data rekanan</h2>
        <dl className="bo-dl">
          <dt>Nama badan usaha</dt>
          <dd>{p.legal_name}</dd>
          <dt>Nama tampil</dt>
          <dd>{p.display_name}</dd>
          <dt>Layanan</dt>
          <dd>{p.capabilities.map((c) => LABEL_LAYANAN[c] ?? c).join(", ")}</dd>
          <dt>Alamat</dt>
          <dd>
            {p.address_line}, {p.city_name}, {p.province_name}
            {p.postal_code === null || p.postal_code === undefined ? "" : ` ${p.postal_code}`}
          </dd>
          <dt>Zona waktu</dt>
          <dd>{labelZona(p.time_zone)}</dd>
          <dt>Sumber sistem</dt>
          <dd>{labelSumber(p.system_source)}</dd>
          <dt>Integrasi</dt>
          <dd>{labelIntegrasi(p.integration_status)}</dd>
        </dl>
      </section>

      <section className="bo-bagian" aria-labelledby="det-dokumen">
        <h2 id="det-dokumen">Dokumen izin usaha</h2>
        {galatDok === null ? null : (
          <Alert variant="danger" title="Dokumen gagal dibuka">
            {galatDok.pesan}
          </Alert>
        )}
        {p.license_documents.length === 0 ? (
          <p className="bo-bantu">Belum ada dokumen.</p>
        ) : (
          <ul className="bo-dokumen">
            {p.license_documents.map((doc, n) => {
              const sd = statusDokumen(doc.review_status);
              return (
                <li key={doc.license_document_id}>
                  <span>
                    <strong>Izin usaha {n + 1}</strong>
                    <span className="bo-sub">
                      {doc.document_number === null || doc.document_number === undefined ? "Tanpa nomor" : `No. ${doc.document_number}`}
                      {" · "}
                      {doc.expires_on === null || doc.expires_on === undefined ? "Masa berlaku tidak diisi" : `Berlaku sampai ${formatTanggal(doc.expires_on)}`}
                    </span>
                  </span>
                  <span className="bo-berkas">
                    <Badge tone={sd.tone}>{sd.label}</Badge>
                    <Button
                      variant="secondary"
                      type="button"
                      aria-label={`Buka dokumen izin usaha ${String(n + 1)}`}
                      onClick={() => void bukaDokumen(doc.license_document_id)}
                    >
                      <Icon name="description" size={18} />
                      Buka
                    </Button>
                  </span>
                </li>
              );
            })}
          </ul>
        )}
        <p className="bo-bantu">Pemeriksaan dan persetujuan dokumen oleh Verifikator menyusul di rilis berikutnya.</p>
      </section>

      <section className="bo-bagian" aria-labelledby="det-rekening">
        <h2 id="det-rekening">Rekening penerima</h2>
        <p>
          {p.settlement.active_account_last4 === null || p.settlement.active_account_last4 === undefined
            ? p.settlement.has_pending_account
              ? "Rekening sudah dimasukkan Keuangan dan menunggu persetujuan Verifikator."
              : "Belum ada rekening. Keuangan memasukkan rekening di menu Keuangan rekanan."
            : `Rekening aktif •••• ${p.settlement.active_account_last4}`}
        </p>
        <div>
          <Link className="rs-btn rs-btn--secondary" href={`/rekanan-keuangan/${p.partner_id}`} prefetch={false}>
            Buka keuangan rekanan
          </Link>
        </div>
      </section>

      {bolehHapus ? (
        <section className="bo-bagian" aria-labelledby="det-hapus">
          <h2 id="det-hapus">Hapus pendaftaran</h2>
          <p className="bo-bantu">Hanya untuk pendaftaran yang salah atau ganda dan masih Menunggu verifikasi. Data disimpan dengan tanda terhapus beserta alasannya.</p>
          <div>
            <Button variant="destructive" type="button" onClick={() => { setHapusBuka(true); }}>
              <Icon name="delete" size={18} />
              Hapus pendaftaran
            </Button>
          </div>
        </section>
      ) : null}

      <Dialog
        open={hapusBuka}
        role="alertdialog"
        title="Hapus pendaftaran rekanan?"
        description={`${p.display_name} tidak lagi tampil di daftar rekanan.`}
        dismissible={!sibuk}
        onClose={() => { setHapusBuka(false); }}
        actions={
          <>
            <Button variant="secondary" type="button" disabled={sibuk} onClick={() => { setHapusBuka(false); }}>
              Batal
            </Button>
            <Button variant="destructive" type="button" loading={sibuk} loadingLabel="Menghapus..." onClick={() => void hapus()}>
              Hapus pendaftaran
            </Button>
          </>
        }
      >
        {galatHapus === null ? null : (
          <Alert variant="danger" title="Pendaftaran tidak dapat dihapus">
            {galatHapus.pesan}
          </Alert>
        )}
        <div className="rs-field">
          <label className="rs-field__label" htmlFor={idAlasan}>
            Alasan penghapusan
          </label>
          <textarea
            id={idAlasan}
            className="rs-field__input bo-textarea"
            maxLength={BATAS.delete_reason}
            rows={3}
            value={alasan}
            aria-invalid={galatAlasan === null ? undefined : true}
            aria-describedby={galatAlasan === null ? undefined : `${idAlasan}-galat`}
            onChange={(e) => {
              setAlasan(e.target.value);
              setGalatAlasan(null);
            }}
          />
          {galatAlasan === null ? null : (
            <p className="rs-field__error" id={`${idAlasan}-galat`}>
              <span aria-hidden="true" className="rs-field__error-icon">
                !
              </span>
              <span>{galatAlasan}</span>
            </p>
          )}
        </div>
      </Dialog>
    </Halaman>
  );
}
