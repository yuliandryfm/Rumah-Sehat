"use client";

import { Alert, Badge, Button, Card, Dialog, Icon, TextField } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useState } from "react";
import {
  KODE,
  buatKlienVerifikasiNakes,
  type AlasanNakes,
  type DetailNakes,
  type Gagal,
  type KlienVerifikasiNakes,
} from "../../lib/verifikasi-nakes/klien.ts";
import {
  BATAS_AFILIASI,
  labelDokumen,
  labelProfesi,
  statusDokumenNakes,
  statusNakes,
  validasiAfiliasi,
  type GalatAfiliasi,
  type IsianAfiliasi,
} from "../../lib/verifikasi-nakes/model.ts";
import { formatTanggal, hariIniWib } from "../../lib/pendaftaran-rekanan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";
import { SyaratPersetujuan } from "./SyaratPersetujuan.tsx";
import { PesanGalat } from "../PesanGalat.tsx";
import type { GalatTampil } from "../../lib/sesi.ts";

export interface DetailVerifikasiNakesProps {
  readonly csrfToken: string;
  readonly healthWorkerId: string;
  /** Hanya untuk test. */
  readonly klien?: KlienVerifikasiNakes;
}

const KOSONG: IsianAfiliasi = { confirmed_on: "", confirmation_method: "", clinic_officer_name: "" };

/**
 * Detail pengajuan tenaga kesehatan (US-203): data diri, klinik penaung, dokumen izin (STR, SIP, penugasan; berkas
 * dibuka lewat URL bertanda tangan berumur pendek, ADR-018, setiap pembukaan tercatat di audit; tombol Buka hanya bila
 * berkas sudah diunggah), konfirmasi afiliasi dari klinik (AC1), dan keputusan: Setujui hanya bila berkas lengkap,
 * masih berlaku, dan afiliasi tercatat (AC2, BR-102); Tolak dengan alasan dari daftar (AC3). Keputusan pertama menang:
 * bila Verifikator lain sudah memutuskan, layar menampilkan pesan lalu memuat keputusan terbaru.
 */
export function DetailVerifikasiNakes({ csrfToken, healthWorkerId, klien }: DetailVerifikasiNakesProps) {
  const api = useMemo(() => klien ?? buatKlienVerifikasiNakes(csrfToken), [klien, csrfToken]);
  const idAlasan = useId();
  const [d, setD] = useState<DetailNakes | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [alasan, setAlasan] = useState<readonly AlasanNakes[]>([]);
  const [galatDok, setGalatDok] = useState<Gagal | null>(null);
  const [isian, setIsian] = useState<IsianAfiliasi>(KOSONG);
  const [galatIsian, setGalatIsian] = useState<GalatAfiliasi>({});
  const [galatAfiliasi, setGalatAfiliasi] = useState<GalatTampil | null>(null);
  const [afiliasiTersimpan, setAfiliasiTersimpan] = useState(false);
  const [ubahAfiliasi, setUbahAfiliasi] = useState(false);
  /** Aksi yang sedang berjalan: "afiliasi", "setujui", atau "tolak". */
  const [proses, setProses] = useState<string | null>(null);
  const [galatKeputusan, setGalatKeputusan] = useState<GalatTampil | null>(null);
  const [setujuBuka, setSetujuBuka] = useState(false);
  const [tolakBuka, setTolakBuka] = useState(false);
  const [kodeAlasan, setKodeAlasan] = useState("");
  const [galatAlasan, setGalatAlasan] = useState<string | null>(null);
  const [galatDialog, setGalatDialog] = useState<GalatTampil | null>(null);

  const muat = useCallback(async () => {
    const h = await api.detail(healthWorkerId);
    if (h.ok) {
      setD(h.data);
      setGalat(null);
    } else setGalat(h);
  }, [api, healthWorkerId]);
  useEffect(() => {
    void muat();
    void api.alasan().then((h) => {
      if (h.ok) setAlasan(h.data);
    });
  }, [api, muat]);

  const bukaDokumen = async (id: string) => {
    setGalatDok(null);
    const h = await api.bukaDokumen(id);
    if (h.ok) window.open(h.data.url, "_blank", "noopener,noreferrer");
    else setGalatDok(h);
  };

  /** Gagal karena keadaan berubah (sudah diputuskan, dokumen berubah): muat ulang supaya layar memuat keadaan terbaru. */
  const perluMuatUlang = (h: Gagal) => h.kode === KODE.sudahDiputuskan || h.kode === KODE.pengajuanBerubah;

  const simpanAfiliasi = async () => {
    if (proses !== null) return;
    const g = validasiAfiliasi(isian, hariIniWib());
    setGalatIsian(g);
    setGalatAfiliasi(null);
    setAfiliasiTersimpan(false);
    if (Object.keys(g).length > 0) return;
    setProses("afiliasi");
    const h = await api.catatAfiliasi(healthWorkerId, isian);
    setProses(null);
    if (h.ok) {
      setAfiliasiTersimpan(true);
      setUbahAfiliasi(false);
      await muat();
      return;
    }
    const per: { -readonly [K in keyof IsianAfiliasi]?: string } = {};
    for (const e of h.isian) {
      if (e.field === "confirmed_on" || e.field === "confirmation_method" || e.field === "clinic_officer_name") per[e.field] = e.message;
    }
    setGalatIsian(per);
    if (Object.keys(per).length === 0) setGalatAfiliasi(h);
    if (perluMuatUlang(h)) await muat();
  };

  const setujui = async () => {
    if (proses !== null || d === null) return;
    setProses("setujui");
    setGalatDialog(null);
    const h = await api.setujui(healthWorkerId, d.documents_version);
    setProses(null);
    if (h.ok) {
      setSetujuBuka(false);
      setGalatKeputusan(null);
      await muat();
      return;
    }
    if (perluMuatUlang(h)) {
      setSetujuBuka(false);
      setGalatKeputusan(h);
      await muat();
      return;
    }
    setGalatDialog(h);
  };

  const tolak = async () => {
    if (proses !== null || d === null) return;
    if (kodeAlasan === "") {
      setGalatAlasan("Pilih alasan penolakan.");
      return;
    }
    setProses("tolak");
    setGalatDialog(null);
    const h = await api.tolak(healthWorkerId, kodeAlasan, d.documents_version);
    setProses(null);
    if (h.ok) {
      setTolakBuka(false);
      setGalatKeputusan(null);
      await muat();
      return;
    }
    if (perluMuatUlang(h)) {
      setTolakBuka(false);
      setGalatKeputusan(h);
      await muat();
      return;
    }
    const isianAlasan = h.isian.find((e) => e.field === "reason_code");
    if (isianAlasan === undefined) setGalatDialog(h);
    else setGalatAlasan(isianAlasan.message);
  };

  const remah = (
    <Link href="/verifikasi-nakes" prefetch={false}>
      Verifikasi tenaga kesehatan
    </Link>
  );

  if (d === null) {
    return (
      <Halaman judul="Detail pengajuan" remah={remah}>
        {galat === null ? (
          <Card loading aria-label="Memuat pengajuan" />
        ) : (
          <Alert variant="danger" title="Pengajuan gagal dimuat">
            <PesanGalat galat={galat} />
          </Alert>
        )}
      </Halaman>
    );
  }

  const st = statusNakes(d.verification_status);
  const labelAlasan = (kode: string | null | undefined) =>
    kode === null || kode === undefined ? null : (alasan.find((a) => a.code === kode)?.label ?? kode);
  const af = d.affiliation ?? null;
  const afBerlaku = af?.current === true;
  const tampilFormAfiliasi = d.can_decide && (!afBerlaku || ubahAfiliasi);
  const siapSetujui = d.checks.documents_complete && d.checks.licenses_valid && d.checks.affiliation_recorded;
  const klinik = d.clinic.display_name ?? "Klinik tidak ditemukan";
  const terakhir = d.last_decision ?? null;

  const mulaiUbahAfiliasi = () => {
    setIsian(af === null ? KOSONG : { confirmed_on: af.confirmed_on, confirmation_method: af.confirmation_method, clinic_officer_name: af.clinic_officer_name });
    setGalatIsian({});
    setGalatAfiliasi(null);
    setAfiliasiTersimpan(false);
    setUbahAfiliasi(true);
  };

  return (
    <Halaman
      judul={d.full_name}
      remah={remah}
      sub={
        <>
          <Badge tone={st.tone}>{st.label}</Badge>
          <span>{labelProfesi(d.profession)}</span>
        </>
      }
      bantu={`Mendaftar ${formatWib(d.registered_at)}.`}
    >
      {galatKeputusan === null ? null : (
        <Alert variant="warning" title="Keputusan tidak tersimpan">
          <PesanGalat galat={galatKeputusan} />
        </Alert>
      )}
      {d.verification_status === "approved" ? (
        <Alert variant="success" title="Tenaga kesehatan disetujui">
          {d.approved_at === null || d.approved_at === undefined ? "Akun tenaga kesehatan aktif." : `Disetujui ${formatWib(d.approved_at)}. Akun tenaga kesehatan aktif.`}
        </Alert>
      ) : null}
      {d.verification_status === "rejected" ? (
        <Alert variant="danger" title="Pengajuan ditolak">
          {labelAlasan(terakhir?.reason_code) === null ? "Tanpa alasan tercatat." : `Alasan: ${labelAlasan(terakhir?.reason_code) ?? ""}`} Tenaga kesehatan dapat
          memperbaiki pengajuan dari aplikasi tenaga kesehatan.
        </Alert>
      ) : null}

      {d.can_decide ? (
        <section className="bo-bagian" aria-labelledby="nk-syarat">
          <h2 id="nk-syarat">Syarat persetujuan</h2>
          <p className="bo-bantu">Pengajuan dapat disetujui setelah ketiga syarat terpenuhi.</p>
          <SyaratPersetujuan
            gaya="lengkap"
            berkas={d.checks.documents_complete}
            berlaku={d.checks.licenses_valid}
            afiliasi={d.checks.affiliation_recorded}
          />
        </section>
      ) : null}

      <section className="bo-bagian" aria-labelledby="nk-data">
        <h2 id="nk-data">Data tenaga kesehatan</h2>
        <dl className="bo-dl">
          <dt>Nama lengkap</dt>
          <dd>{d.full_name}</dd>
          <dt>Profesi</dt>
          <dd>{labelProfesi(d.profession)}</dd>
          <dt>Klinik penaung</dt>
          <dd>
            {klinik}
            {d.clinic.city_name === null || d.clinic.city_name === undefined ? "" : `, ${d.clinic.city_name}`}
            {d.clinic.active ? "" : " (tidak aktif)"}
          </dd>
        </dl>
      </section>

      <section className="bo-bagian" aria-labelledby="nk-dokumen">
        <h2 id="nk-dokumen">Dokumen izin</h2>
        {d.can_decide ? (
          <p className="bo-bantu">Buka setiap berkas, lalu cocokkan nama, nomor, dan tanggal berakhir dengan isian tenaga kesehatan.</p>
        ) : null}
        {galatDok === null ? null : (
          <Alert variant="danger" title="Berkas gagal dibuka">
            <PesanGalat galat={galatDok} />
          </Alert>
        )}
        {d.licenses.length === 0 ? (
          <p className="bo-bantu">Belum ada dokumen.</p>
        ) : (
          <ul className="bo-dokumen">
            {d.licenses.map((doc) => {
              const sd = statusDokumenNakes(doc.review_status);
              const nama = labelDokumen(doc.document_type_code);
              return (
                <li key={doc.license_id}>
                  <span>
                    <strong>{nama}</strong>
                    <span className="bo-sub">
                      {doc.document_number === null || doc.document_number === undefined ? "Tanpa nomor" : `No. ${doc.document_number}`}
                      {doc.expires_on === null || doc.expires_on === undefined
                        ? ""
                        : doc.expired
                          ? ` · Berakhir ${formatTanggal(doc.expires_on)} (sudah lewat)`
                          : ` · Berlaku sampai ${formatTanggal(doc.expires_on)}`}
                    </span>
                    {doc.has_file ? null : <span className="bo-sub bo-dokumen__alasan">Berkas belum diunggah tenaga kesehatan.</span>}
                  </span>
                  <span className="bo-berkas">
                    <Badge tone={sd.tone}>{sd.label}</Badge>
                    {doc.has_file ? (
                      <Button variant="secondary" type="button" aria-label={`Buka berkas ${nama}`} onClick={() => void bukaDokumen(doc.license_id)}>
                        <Icon name="description" size={18} />
                        Buka
                      </Button>
                    ) : null}
                  </span>
                </li>
              );
            })}
          </ul>
        )}
      </section>

      <section className="bo-bagian" aria-labelledby="nk-afiliasi">
        <h2 id="nk-afiliasi">Konfirmasi afiliasi klinik</h2>
        {d.can_decide ? (
          <p className="bo-bantu">Hubungi {klinik} untuk memastikan tenaga kesehatan ini bertugas di sana, lalu catat hasilnya.</p>
        ) : null}
        {afiliasiTersimpan ? (
          <Alert variant="success" title="Konfirmasi afiliasi tersimpan">
            Pengajuan dapat disetujui bila syarat lain sudah terpenuhi.
          </Alert>
        ) : null}
        {af === null || (tampilFormAfiliasi && ubahAfiliasi) ? null : (
          <>
            {afBerlaku ? null : <p className="bo-bantu">Catatan berikut dari pengajuan sebelumnya dan tidak berlaku untuk pengajuan ini.</p>}
            <dl className="bo-dl">
              <dt>Tanggal konfirmasi</dt>
              <dd>{formatTanggal(af.confirmed_on)}</dd>
              <dt>Cara konfirmasi</dt>
              <dd>{af.confirmation_method}</dd>
              <dt>Petugas klinik</dt>
              <dd>{af.clinic_officer_name}</dd>
              <dt>Dicatat</dt>
              <dd>{formatWib(af.recorded_at)}</dd>
            </dl>
          </>
        )}
        {d.can_decide && afBerlaku && !ubahAfiliasi ? (
          <div>
            <Button variant="secondary" type="button" onClick={mulaiUbahAfiliasi}>
              <Icon name="edit" size={18} />
              Ubah konfirmasi
            </Button>
          </div>
        ) : null}
        {af === null && !d.can_decide ? <p className="bo-bantu">Tidak ada konfirmasi afiliasi tercatat.</p> : null}
        {tampilFormAfiliasi ? (
          <form
            className="bo-form"
            noValidate
            onSubmit={(e) => {
              e.preventDefault();
              void simpanAfiliasi();
            }}
          >
            {galatAfiliasi === null ? null : (
              <Alert variant="danger" title="Konfirmasi tidak tersimpan">
                <PesanGalat galat={galatAfiliasi} />
              </Alert>
            )}
            <div className="bo-grid-2">
              <TextField
                label="Tanggal konfirmasi"
                type="date"
                value={isian.confirmed_on}
                max={hariIniWib()}
                onChange={(e) => { setIsian({ ...isian, confirmed_on: e.target.value }); }}
                hint="Tanggal klinik mengonfirmasi, WIB."
                {...(galatIsian.confirmed_on === undefined ? {} : { error: galatIsian.confirmed_on })}
              />
              <TextField
                label="Nama petugas klinik"
                value={isian.clinic_officer_name}
                maxLength={BATAS_AFILIASI.clinic_officer_name}
                autoComplete="off"
                onChange={(e) => { setIsian({ ...isian, clinic_officer_name: e.target.value }); }}
                hint="Petugas klinik yang memberi konfirmasi."
                {...(galatIsian.clinic_officer_name === undefined ? {} : { error: galatIsian.clinic_officer_name })}
              />
            </div>
            <TextField
              label="Cara konfirmasi"
              value={isian.confirmation_method}
              maxLength={BATAS_AFILIASI.confirmation_method}
              autoComplete="off"
              onChange={(e) => { setIsian({ ...isian, confirmation_method: e.target.value }); }}
              hint="Misalnya telepon ke nomor resmi klinik atau email dari alamat resmi klinik."
              {...(galatIsian.confirmation_method === undefined ? {} : { error: galatIsian.confirmation_method })}
            />
            <div className="bo-tombol-baris">
              {ubahAfiliasi ? (
                <Button variant="secondary" type="button" disabled={proses === "afiliasi"} onClick={() => { setUbahAfiliasi(false); }}>
                  Batal
                </Button>
              ) : null}
              <Button variant="primary" type="submit" loading={proses === "afiliasi"} loadingLabel="Menyimpan...">
                <Icon name="check" size={18} />
                Simpan konfirmasi
              </Button>
            </div>
          </form>
        ) : null}
      </section>

      {d.can_decide ? (
        <section className="bo-bagian bo-verif-rekanan" aria-labelledby="nk-keputusan">
          <h2 id="nk-keputusan">Keputusan verifikasi</h2>
          <p>
            {siapSetujui
              ? "Semua syarat terpenuhi. Tenaga kesehatan siap disetujui."
              : !d.checks.affiliation_recorded
                ? "Catat konfirmasi afiliasi dari klinik sebelum menyetujui."
                : !d.checks.documents_complete
                  ? "Berkas STR dan SIP belum lengkap. Tolak dengan alasan bila tenaga kesehatan perlu mengunggah ulang."
                  : "STR atau SIP sudah berakhir sehingga pengajuan tidak dapat disetujui."}
          </p>
          <div className="bo-tombol-baris">
            <Button
              variant="secondary"
              type="button"
              disabled={proses !== null}
              onClick={() => {
                setKodeAlasan("");
                setGalatAlasan(null);
                setGalatDialog(null);
                setTolakBuka(true);
              }}
            >
              <Icon name="close" size={18} />
              Tolak pengajuan
            </Button>
            <Button
              variant="primary"
              type="button"
              disabled={!siapSetujui || proses !== null}
              onClick={() => {
                setGalatDialog(null);
                setSetujuBuka(true);
              }}
            >
              <Icon name="shield" size={18} />
              Setujui tenaga kesehatan
            </Button>
          </div>
        </section>
      ) : null}

      <Dialog
        open={setujuBuka}
        role="alertdialog"
        title="Setujui tenaga kesehatan?"
        description={`${d.full_name} berstatus Disetujui dan akun tenaga kesehatannya aktif. Keputusan ini tidak dapat dibatalkan.`}
        dismissible={proses !== "setujui"}
        onClose={() => { setSetujuBuka(false); }}
        actions={
          <>
            <Button variant="secondary" type="button" disabled={proses === "setujui"} onClick={() => { setSetujuBuka(false); }}>
              Batal
            </Button>
            <Button variant="primary" type="button" loading={proses === "setujui"} loadingLabel="Menyetujui..." onClick={() => void setujui()}>
              Setujui tenaga kesehatan
            </Button>
          </>
        }
      >
        {galatDialog === null ? null : (
          <Alert variant="danger" title="Belum dapat disetujui">
            <PesanGalat galat={galatDialog} />
          </Alert>
        )}
      </Dialog>

      <Dialog
        open={tolakBuka}
        role="alertdialog"
        title="Tolak pengajuan tenaga kesehatan?"
        description={`${d.full_name} berstatus Ditolak dengan alasan yang Anda pilih dan dapat memperbaiki pengajuan.`}
        dismissible={proses !== "tolak"}
        onClose={() => { setTolakBuka(false); }}
        actions={
          <>
            <Button variant="secondary" type="button" disabled={proses === "tolak"} onClick={() => { setTolakBuka(false); }}>
              Batal
            </Button>
            <Button variant="destructive" type="button" loading={proses === "tolak"} loadingLabel="Menyimpan..." onClick={() => void tolak()}>
              Tolak pengajuan
            </Button>
          </>
        }
      >
        {galatDialog === null ? null : (
          <Alert variant="danger" title="Keputusan tidak tersimpan">
            <PesanGalat galat={galatDialog} />
          </Alert>
        )}
        <div className="rs-field">
          <label className="rs-field__label" htmlFor={idAlasan}>
            Alasan penolakan
          </label>
          <select
            id={idAlasan}
            className="rs-field__input"
            value={kodeAlasan}
            aria-invalid={galatAlasan === null ? undefined : true}
            aria-describedby={galatAlasan === null ? undefined : `${idAlasan}-galat`}
            onChange={(e) => {
              setKodeAlasan(e.target.value);
              setGalatAlasan(null);
            }}
          >
            <option value="">Pilih alasan</option>
            {alasan.map((a) => (
              <option key={a.code} value={a.code}>
                {a.label}
              </option>
            ))}
          </select>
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
