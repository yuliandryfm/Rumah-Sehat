"use client";

import { RC } from "@rs/api-client";
import { Alert, Badge, Button, Card, Dialog, Icon, RadioCard, RadioCardGroup } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { ISIAN_BUKTI, buatKlienHakSubjek, type Gagal, type KlienHakSubjek } from "../../lib/hak-subjek/klien.ts";
import type { KlienPerbaikan } from "../../lib/hak-subjek/perbaikan.ts";
import {
  BATAS_TANGGAPAN,
  CATATAN_JENIS,
  JENIS_BUKTI,
  CATATAN_PEMBATASAN_KELUARGA,
  LABEL_ALASAN,
  LABEL_ALASAN_CABUT,
  LABEL_JENIS,
  LABEL_PELAKU,
  LABEL_PEMROSESAN,
  LABEL_STATUS,
  LABEL_TANDA,
  NADA_PEMROSESAN,
  NADA_STATUS,
  NADA_TANDA,
  URUTAN_ALASAN,
  alasanCabutUntuk,
  bolehSelesai,
  membatasi,
  periksaBukti,
  labelAlasan,
  formatSisa,
  formatWib,
  type AlasanCabut,
  type AlasanTolak,
  type DetailPermintaan as Detail,
  type StatusPemrosesan,
} from "../../lib/hak-subjek/model.ts";
import { Halaman } from "../Halaman.tsx";
import { LayarTanpaAksesHakSubjek } from "./LayarTanpaAksesHakSubjek.tsx";
import { PerbaikanDataSubjek } from "./PerbaikanDataSubjek.tsx";

export interface DetailHakSubjekProps {
  readonly csrfToken: string;
  readonly requestId: string;
  /** Hanya untuk test. */
  readonly klien?: KlienHakSubjek;
  /** Hanya untuk test: pengganti `window.open` saat membuka bukti. */
  readonly bukaUrl?: (url: string) => void;
  /** Hanya untuk test (perbaikan data subjek, US-1603 AC5). */
  readonly klienPerbaikan?: KlienPerbaikan;
}

function Remah() {
  return (
    <>
      <Link href="/hak-subjek" prefetch={false}>
        Hak subjek data
      </Link>
      <Icon name="chevron_right" size={16} />
      <span>Permintaan</span>
    </>
  );
}

function PeringatanBatas({ d }: { d: Detail }) {
  if (d.urgency === "urgent") {
    return (
      <Alert variant="warning" title={`Mendesak: ${formatSisa(d.seconds_remaining).toLowerCase()} menuju batas`}>
        Batas 3 x 24 jam berakhir {formatWib(d.due_at)}. Selesaikan atau tolak permintaan ini sebelum batas.
      </Alert>
    );
  }
  if (d.urgency === "overdue") {
    return (
      <Alert variant="danger" title={`Batas waktu sudah ${formatSisa(d.seconds_remaining).toLowerCase()}`}>
        Batas 3 x 24 jam berakhir {formatWib(d.due_at)}. Putuskan permintaan ini secepatnya; keterlambatan tetap tercatat.
      </Alert>
    );
  }
  return null;
}

function BadgePemrosesan({ status }: { status: StatusPemrosesan | null }) {
  if (status === null) return <span className="bo-sub">Tidak diketahui (data pasien terhapus)</span>;
  return <Badge tone={NADA_PEMROSESAN[status]}>{LABEL_PEMROSESAN[status]}</Badge>;
}

const PESAN_SUDAH_DICABUT = "Akun pasien tidak sedang dibatasi, mungkin pembatasan baru saja dicabut Petugas PDP lain. Halaman dimuat ulang.";

/**
 * Halaman permintaan hak subjek data untuk Petugas PDP (US-1603): data permintaan, bukti autentikasi ulang pemohon,
 * keterangan pemohon, riwayat status, lalu tindakan sesuai status: mulai proses (Diterima) atau keputusan dengan
 * tanggapan tertulis (Diproses). Tanggapan tampil di aplikasi pasien. Pembukaan halaman tercatat E-05 di server.
 */
export function DetailHakSubjek({ csrfToken, requestId, klien, bukaUrl, klienPerbaikan }: DetailHakSubjekProps) {
  const api = useMemo(() => klien ?? buatKlienHakSubjek(csrfToken), [klien, csrfToken]);
  const [detail, setDetail] = useState<Detail | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [galatAksi, setGalatAksi] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const [hasil, setHasil] = useState<"completed" | "rejected" | "">("");
  const [alasan, setAlasan] = useState<AlasanTolak | "">("");
  const [tanggapan, setTanggapan] = useState("");
  const [bukti, setBukti] = useState<File | null>(null);
  // Kunci input berkas: diganti untuk mengosongkan pilihan berkas setelah keputusan terkirim.
  const [kunciBukti, setKunciBukti] = useState(0);
  const [galatIsian, setGalatIsian] = useState<Record<string, string>>({});
  // Galat per isian hilang begitu isian itu diubah, supaya pesan merah tidak tertinggal di isian yang sudah benar.
  const hapusGalat = (kunci: string): void => {
    setGalatIsian((g) => {
      if (g[kunci] === undefined) return g;
      return Object.fromEntries(Object.entries(g).filter(([k]) => k !== kunci));
    });
  };
  const [konfirmasi, setKonfirmasi] = useState(false);
  const [alasanCabut, setAlasanCabut] = useState<AlasanCabut | "">("");
  const [konfirmasiCabut, setKonfirmasiCabut] = useState(false);
  const idAlasan = useId();
  const idTanggapan = useId();
  const idBukti = useId();

  const muat = useCallback(async () => {
    const h = await api.detail(requestId);
    if (!h.ok) {
      setGalat(h);
      return;
    }
    setGalat(null);
    setDetail(h.data);
  }, [api, requestId]);

  useEffect(() => {
    void muat();
  }, [muat]);

  if (galat?.status === 403 && galat.kode !== RC.csrfDitolak) return <LayarTanpaAksesHakSubjek />;
  if (galat !== null) {
    return (
      <Halaman judul="Permintaan hak subjek data" remah={<Remah />}>
        <Alert variant="danger" title="Permintaan gagal dimuat">
          {galat.pesan}
        </Alert>
        <Link href="/hak-subjek" className="rs-btn rs-btn--text">
          Kembali ke antrean
        </Link>
      </Halaman>
    );
  }
  if (detail === null) return <Card loading aria-label="Memuat permintaan" />;

  const d = detail;
  const subjekPemilik = d.subject_is_account_owner === true;
  const jenisMembatasi = membatasi(d.request_type);
  const catatan = jenisMembatasi && !subjekPemilik ? CATATAN_PEMBATASAN_KELUARGA : CATATAN_JENIS[d.request_type];
  const selesaiBoleh = bolehSelesai(d.request_type, d.subject_is_account_owner);
  const keteranganSelesai = selesaiBoleh
    ? jenisMembatasi
      ? "Permintaan dipenuhi; akun pasien dibatasi."
      : "Permintaan dipenuhi."
    : d.request_type === "erasure"
      ? "Belum tersedia untuk penghapusan."
      : "Belum tersedia untuk anggota keluarga.";
  const pilihanCabut = alasanCabutUntuk(d.request_type);
  // Satu-satunya alasan yang sah langsung terpilih (pembatasan hanya dicabut atas permintaan pasien).
  const alasanCabutAktif: AlasanCabut | "" = alasanCabut !== "" ? alasanCabut : pilihanCabut.length === 1 ? (pilihanCabut[0] ?? "") : "";
  const panelPembatasan = d.status === "completed" && jenisMembatasi && subjekPemilik;

  const mulai = async () => {
    setSibuk(true);
    setInfo(null);
    const h = await api.mulai(d.request_id);
    setSibuk(false);
    if (!h.ok) {
      setGalatAksi(h);
      if (h.status === 409) await muat();
      return;
    }
    setGalatAksi(null);
    setInfo("Permintaan berstatus Diproses. Pasien melihat tahap ini di aplikasi.");
    await muat();
  };

  const periksa = (): boolean => {
    const g: Record<string, string> = {};
    if (hasil === "") g["outcome"] = "Pilih hasil: Selesai atau Tolak.";
    if (hasil === "rejected" && alasan === "") g["reason_code"] = "Pilih alasan penolakan.";
    if (tanggapan.trim() === "") g["response"] = "Tanggapan kepada pasien wajib diisi.";
    const masalahBukti = bukti === null ? null : periksaBukti(bukti);
    if (masalahBukti !== null) g["bukti"] = masalahBukti;
    setGalatIsian(g);
    return Object.keys(g).length === 0;
  };

  const kirim = async () => {
    if (hasil === "") return;
    setSibuk(true);
    setInfo(null);
    const h = await api.putuskan(d.request_id, {
      hasil,
      tanggapan,
      ...(hasil === "rejected" && alasan !== "" ? { alasan } : {}),
      ...(bukti === null ? {} : { bukti }),
    });
    setSibuk(false);
    setKonfirmasi(false);
    if (!h.ok) {
      setGalatAksi(h);
      // Galat berkas dari API (slot, jenis, ukuran) ditampilkan di isian berkas bukti.
      const isian: Record<string, string> = {};
      for (const [k, v] of Object.entries(h.isian)) isian[ISIAN_BUKTI.includes(k) ? "bukti" : k] = v;
      if (bukti !== null && (h.status === 413 || h.status === 415)) isian["bukti"] = h.pesan;
      setGalatIsian(isian);
      if (h.status === 409) await muat();
      return;
    }
    setGalatAksi(null);
    setGalatIsian({});
    setTanggapan("");
    setBukti(null);
    setKunciBukti((k) => k + 1);
    setInfo(
      hasil === "completed"
        ? jenisMembatasi
          ? 'Permintaan Selesai. Akun pasien kini berstatus "Pemrosesan dibatasi"; tanggapan tampil di aplikasi pasien.'
          : "Permintaan Selesai. Tanggapan tampil di aplikasi pasien."
        : "Permintaan Ditolak. Alasan dan tanggapan tampil di aplikasi pasien.",
    );
    await muat();
  };

  const cabut = async () => {
    if (alasanCabutAktif === "") {
      setGalatIsian({ reason: "Pilih alasan pencabutan." });
      setKonfirmasiCabut(false);
      return;
    }
    setSibuk(true);
    setInfo(null);
    const h = await api.cabutPembatasan(d.request_id, alasanCabutAktif);
    setSibuk(false);
    setKonfirmasiCabut(false);
    if (!h.ok) {
      setGalatAksi(h.status === 409 ? { ...h, pesan: PESAN_SUDAH_DICABUT } : h);
      setGalatIsian({ ...h.isian });
      if (h.status === 409) await muat();
      return;
    }
    setGalatAksi(null);
    setGalatIsian({});
    setAlasanCabut("");
    setInfo(`Pembatasan dicabut. Status akun pasien: ${LABEL_PEMROSESAN[h.data.processing_status]}.`);
    await muat();
  };

  const bukaBukti = async () => {
    setInfo(null);
    const h = await api.bukaBukti(d.request_id);
    if (!h.ok) {
      setGalatAksi(h.status === 404 ? { ...h, pesan: "Berkas bukti tidak ditemukan untuk permintaan ini." } : h);
      return;
    }
    setGalatAksi(null);
    if (bukaUrl !== undefined) bukaUrl(h.data.url);
    else window.open(h.data.url, "_blank", "noopener,noreferrer");
  };

  const sisaKarakter = BATAS_TANGGAPAN - tanggapan.length;

  return (
    <Halaman
      judul={<>Permintaan {d.request_number}</>}
      remah={<Remah />}
      sub={
        <span className="bo-aksi">
          <Badge tone={NADA_STATUS[d.status]}>{LABEL_STATUS[d.status]}</Badge>
          {d.urgency === "closed" || d.urgency === "on_track" ? null : <Badge tone={NADA_TANDA[d.urgency]}>{LABEL_TANDA[d.urgency]}</Badge>}
        </span>
      }
      bantu={
        <>
          {LABEL_JENIS[d.request_type]} untuk{" "}
          {d.subject_is_account_owner === true ? "pemilik akun" : d.subject_is_account_owner === false ? "anggota keluarga pemilik akun" : "subjek data"}.
          Diajukan {formatWib(d.created_at)}.
        </>
      }
    >
      <p>
        <Link href="/hak-subjek" className="rs-btn rs-btn--text">
          Kembali ke antrean
        </Link>
      </p>
      {info === null ? null : <Alert variant="success" title={info} />}
      {galatAksi === null ? null : (
        <Alert variant={galatAksi.status === 409 ? "warning" : "danger"} title="Tindakan gagal">
          {galatAksi.pesan}
        </Alert>
      )}
      <PeringatanBatas d={d} />

      <div className="bo-dua">
        <div className="bo-form">
          <section className="bo-panel" aria-labelledby="judul-keterangan">
            <h2 id="judul-keterangan">Keterangan pemohon</h2>
            {d.detail === null ? <p className="bo-sub">Pemohon tidak menulis keterangan.</p> : <p className="bo-teks-panjang">{d.detail}</p>}
          </section>

          {d.status === "received" ? (
            <section className="bo-panel" aria-labelledby="judul-tindakan">
              <h2 id="judul-tindakan">Tindakan</h2>
              <p>
                Mulai proses untuk menandai bahwa permintaan sedang Anda tangani. Pasien melihat tahap &quot;Diproses&quot; di aplikasi. Keputusan dan tanggapan
                diisi setelah itu.
              </p>
              <div className="bo-aksi">
                <Button variant="primary" loading={sibuk} onClick={() => void mulai()}>
                  Mulai proses
                </Button>
              </div>
            </section>
          ) : null}

          {d.status === "in_progress" && d.request_type === "rectification" ? (
            <PerbaikanDataSubjek
              csrfToken={csrfToken}
              requestId={d.request_id}
              subjekPemilik={d.subject_is_account_owner}
              onKonflik={() => void muat()}
              {...(klienPerbaikan === undefined ? {} : { klien: klienPerbaikan })}
            />
          ) : null}

          {d.status === "in_progress" ? (
            <section className="bo-panel" aria-labelledby="judul-keputusan">
              <h2 id="judul-keputusan">Keputusan dan tanggapan</h2>
              {catatan === undefined ? null : (
                <Alert variant="info" title={`Catatan untuk ${LABEL_JENIS[d.request_type].toLowerCase()}`}>
                  {catatan}
                </Alert>
              )}
              <div className="bo-form">
                <RadioCardGroup legend="Hasil" {...(galatIsian["outcome"] === undefined ? {} : { error: galatIsian["outcome"] })}>
                  <RadioCard
                    name="hasil"
                    title="Selesai"
                    description={keteranganSelesai}
                    checked={hasil === "completed"}
                    disabled={!selesaiBoleh}
                    onChange={() => {
                      setHasil("completed");
                      hapusGalat("outcome");
                    }}
                  />
                  <RadioCard
                    name="hasil"
                    title="Tolak"
                    description="Permintaan tidak dipenuhi, dengan alasan."
                    checked={hasil === "rejected"}
                    onChange={() => {
                      setHasil("rejected");
                      hapusGalat("outcome");
                    }}
                  />
                </RadioCardGroup>
                {hasil === "rejected" ? (
                  <div className="rs-field">
                    <label className="rs-field__label" htmlFor={idAlasan}>
                      Alasan penolakan
                    </label>
                    <select
                      id={idAlasan}
                      className="rs-field__input"
                      value={alasan}
                      aria-invalid={galatIsian["reason_code"] === undefined ? undefined : true}
                      onChange={(e) => {
                        setAlasan(e.target.value as AlasanTolak | "");
                        hapusGalat("reason_code");
                      }}
                    >
                      <option value="">Pilih alasan</option>
                      {URUTAN_ALASAN.map((a) => (
                        <option key={a} value={a}>
                          {LABEL_ALASAN[a]}
                        </option>
                      ))}
                    </select>
                    {galatIsian["reason_code"] === undefined ? null : (
                      <p role="alert" className="rs-field__error">
                        <span aria-hidden="true" className="rs-field__error-icon">
                          !
                        </span>
                        <span>{galatIsian["reason_code"]}</span>
                      </p>
                    )}
                  </div>
                ) : null}
                <div className="rs-field">
                  <label className="rs-field__label" htmlFor={idTanggapan}>
                    Tanggapan kepada pasien
                  </label>
                  <textarea
                    id={idTanggapan}
                    className="rs-field__input bo-textarea"
                    rows={6}
                    maxLength={BATAS_TANGGAPAN}
                    value={tanggapan}
                    aria-describedby={`${idTanggapan}-bantu`}
                    aria-invalid={galatIsian["response"] === undefined ? undefined : true}
                    onChange={(e) => {
                      setTanggapan(e.target.value);
                      hapusGalat("response");
                    }}
                  />
                  <p id={`${idTanggapan}-bantu`} className="bo-bantu">
                    Tampil apa adanya di aplikasi pasien. {hasil === "rejected" ? "Jelaskan alasan penolakan dengan bahasa yang mudah dipahami. " : ""}
                    Sisa {sisaKarakter.toLocaleString("id-ID")} karakter.
                  </p>
                  {galatIsian["response"] === undefined ? null : (
                    <p role="alert" className="rs-field__error">
                      <span aria-hidden="true" className="rs-field__error-icon">
                        !
                      </span>
                      <span>{galatIsian["response"]}</span>
                    </p>
                  )}
                </div>
                <div className="rs-field">
                  <label className="rs-field__label" htmlFor={idBukti}>
                    Berkas bukti pengerjaan (opsional)
                  </label>
                  <input
                    key={kunciBukti}
                    id={idBukti}
                    className="rs-field__input"
                    type="file"
                    accept={JENIS_BUKTI.join(",")}
                    aria-describedby={`${idBukti}-bantu`}
                    aria-invalid={galatIsian["bukti"] === undefined ? undefined : true}
                    onChange={(e) => {
                      setBukti(e.target.files?.[0] ?? null);
                      hapusGalat("bukti");
                    }}
                  />
                  <p id={`${idBukti}-bantu`} className="bo-bantu">
                    Mis. surat tanggapan yang dikirim di luar sistem atau tangkapan layar hasil perbaikan. PDF paling besar 10 MB, JPG atau PNG paling besar
                    5 MB. Hanya untuk catatan internal Petugas PDP; tidak dikirim ke pasien.
                  </p>
                  {galatIsian["bukti"] === undefined ? null : (
                    <p role="alert" className="rs-field__error">
                      <span aria-hidden="true" className="rs-field__error-icon">
                        !
                      </span>
                      <span>{galatIsian["bukti"]}</span>
                    </p>
                  )}
                </div>
                <div className="bo-aksi">
                  <Button
                    variant={hasil === "rejected" ? "destructive" : "primary"}
                    disabled={sibuk}
                    onClick={() => {
                      if (periksa()) setKonfirmasi(true);
                    }}
                  >
                    {hasil === "rejected" ? "Tolak dan kirim tanggapan" : "Selesaikan dan kirim tanggapan"}
                  </Button>
                </div>
              </div>
            </section>
          ) : null}

          {panelPembatasan ? (
            <section className="bo-panel" aria-labelledby="judul-pembatasan">
              <h2 id="judul-pembatasan">Pembatasan pemrosesan</h2>
              {d.processing_status === "restricted" ? (
                <>
                  <p>
                    Akun pasien berstatus <BadgePemrosesan status="restricted" /> karena permintaan ini. Pemesanan dan pembayaran layanan baru ditolak
                    sampai pembatasan dicabut.
                  </p>
                  <RadioCardGroup legend="Alasan pencabutan" {...(galatIsian["reason"] === undefined ? {} : { error: galatIsian["reason"] })}>
                    {pilihanCabut.map((a) => (
                      <RadioCard
                        key={a}
                        name="alasan-cabut"
                        title={LABEL_ALASAN_CABUT[a]}
                        description={
                          a === "objection_decided"
                            ? "Keberatan pasien sudah selesai diputuskan."
                            : "Pasien meminta agar pembatasan pemrosesan datanya diakhiri."
                        }
                        checked={alasanCabutAktif === a}
                        onChange={() => {
                          setAlasanCabut(a);
                          hapusGalat("reason");
                        }}
                      />
                    ))}
                  </RadioCardGroup>
                  <div className="bo-aksi">
                    <Button
                      variant="secondary"
                      disabled={sibuk}
                      onClick={() => {
                        if (alasanCabutAktif === "") {
                          setGalatIsian({ reason: "Pilih alasan pencabutan." });
                          return;
                        }
                        setKonfirmasiCabut(true);
                      }}
                    >
                      Cabut pembatasan
                    </Button>
                  </div>
                </>
              ) : (
                <p>
                  Pembatasan dari permintaan ini tidak berlaku lagi. Status akun pasien saat ini: <BadgePemrosesan status={d.processing_status} />
                </p>
              )}
            </section>
          ) : null}

          {d.response === null ? null : (
            <section className="bo-panel" aria-labelledby="judul-tanggapan">
              <h2 id="judul-tanggapan">Tanggapan kepada pasien</h2>
              <p className="bo-kecil">Dikirim {formatWib(d.response.responded_at)}</p>
              {d.response.text === null ? (
                <p className="bo-sub">Isi tanggapan sudah dimusnahkan sesuai retensi.</p>
              ) : (
                <p className="bo-teks-panjang">{d.response.text}</p>
              )}
            </section>
          )}

          {d.response === null ? null : (
            <section className="bo-panel" aria-labelledby="judul-bukti">
              <h2 id="judul-bukti">Bukti pengerjaan</h2>
              {d.evidence_attached ? (
                <>
                  <div className="bo-aksi">
                    <Button variant="secondary" onClick={() => void bukaBukti()}>
                      Buka bukti
                    </Button>
                  </div>
                  <p className="bo-bantu">Catatan internal, tidak tampil ke pasien. Tautan berlaku singkat dan setiap pembukaan tercatat di audit trail.</p>
                </>
              ) : (
                <p className="bo-sub">Tidak ada berkas bukti yang dilampirkan.</p>
              )}
            </section>
          )}
        </div>

        <div className="bo-form">
          <section className="bo-panel" aria-labelledby="judul-data">
            <h2 id="judul-data">Data permintaan</h2>
            <dl className="bo-dl">
              <dt>Nomor</dt>
              <dd>{d.request_number}</dd>
              <dt>Jenis</dt>
              <dd>{LABEL_JENIS[d.request_type]}</dd>
              <dt>Subjek data</dt>
              <dd>
                {d.subject_is_account_owner === null
                  ? "Tidak diketahui (data penerima layanan terhapus)"
                  : d.subject_is_account_owner
                    ? "Pemilik akun"
                    : "Anggota keluarga pemilik akun"}
              </dd>
              <dt>Status pemrosesan akun</dt>
              <dd>
                <BadgePemrosesan status={d.processing_status} />
              </dd>
              <dt>Verifikasi pemohon</dt>
              <dd>Masuk ulang dengan password {formatWib(d.reauthenticated_at)}</dd>
              <dt>Diajukan</dt>
              <dd>{formatWib(d.created_at)}</dd>
              <dt>Batas waktu</dt>
              <dd>
                {formatWib(d.due_at)}
                {d.urgency === "closed" ? null : <span className="bo-kecil"> ({formatSisa(d.seconds_remaining).toLowerCase()})</span>}
              </dd>
              <dt>ID pasien</dt>
              <dd className="bo-kecil">{d.patient_id}</dd>
              <dt>ID penerima layanan</dt>
              <dd className="bo-kecil">{d.care_recipient_id}</dd>
            </dl>
          </section>

          <section className="bo-panel" aria-labelledby="judul-riwayat">
            <h2 id="judul-riwayat">Riwayat status</h2>
            <ol className="bo-riwayat-dsr">
              {d.stages.map((s, i) => (
                <li key={`${s.status}-${String(i)}`}>
                  <Badge tone={NADA_STATUS[s.status]}>{LABEL_STATUS[s.status]}</Badge>
                  <span className="bo-kecil">
                    {formatWib(s.changed_at)} · {LABEL_PELAKU[s.actor_type] ?? s.actor_type}
                  </span>
                  {s.reason_code === null ? null : <span className="bo-kecil">Alasan: {labelAlasan(s.reason_code)}</span>}
                </li>
              ))}
            </ol>
          </section>
        </div>
      </div>

      <Dialog
        open={konfirmasi}
        role="alertdialog"
        title={hasil === "rejected" ? "Tolak permintaan ini?" : "Selesaikan permintaan ini?"}
        description={
          <>
            Tanggapan dikirim ke aplikasi pasien dan status menjadi {hasil === "rejected" ? "Ditolak" : "Selesai"}. Keputusan tidak dapat diubah setelah
            dikirim.
            {hasil === "completed" && jenisMembatasi
              ? ' Akun pasien langsung berstatus "Pemrosesan dibatasi": pemesanan dan pembayaran layanan baru ditolak sampai pembatasan dicabut.'
              : null}
          </>
        }
        dismissible={!sibuk}
        onClose={() => {
          setKonfirmasi(false);
        }}
        actions={
          <>
            <Button
              variant="text"
              disabled={sibuk}
              onClick={() => {
                setKonfirmasi(false);
              }}
            >
              Periksa lagi
            </Button>
            <Button variant={hasil === "rejected" ? "destructive" : "primary"} loading={sibuk} onClick={() => void kirim()}>
              {hasil === "rejected" ? "Tolak permintaan" : "Selesaikan permintaan"}
            </Button>
          </>
        }
      >
        {hasil === "rejected" && alasan !== "" ? <p>Alasan: {LABEL_ALASAN[alasan]}</p> : null}
        <p>{bukti === null ? "Tanpa berkas bukti pengerjaan." : "Berkas bukti pengerjaan ikut diunggah dan disimpan sebagai catatan internal."}</p>
      </Dialog>

      <Dialog
        open={konfirmasiCabut}
        role="alertdialog"
        title="Cabut pembatasan pemrosesan?"
        description={
          <>
            Akun pasien kembali ke status sebelum dibatasi: Normal, atau Persetujuan ditarik bila pasien sedang menarik persetujuan utamanya. Pencabutan
            tercatat di audit trail.
          </>
        }
        dismissible={!sibuk}
        onClose={() => {
          setKonfirmasiCabut(false);
        }}
        actions={
          <>
            <Button
              variant="text"
              disabled={sibuk}
              onClick={() => {
                setKonfirmasiCabut(false);
              }}
            >
              Periksa lagi
            </Button>
            <Button variant="primary" loading={sibuk} onClick={() => void cabut()}>
              Cabut pembatasan
            </Button>
          </>
        }
      >
        {alasanCabutAktif === "" ? null : <p>Alasan: {LABEL_ALASAN_CABUT[alasanCabutAktif]}</p>}
      </Dialog>
    </Halaman>
  );
}
