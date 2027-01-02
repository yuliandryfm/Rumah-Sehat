"use client";

import { RC } from "@rs/api-client";
import { Alert, Badge, Button, Card, Icon } from "@rs/ui";
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { formatLama, jamWib, labelJumlah, menitSejak, persenUmur } from "../../lib/beranda/ringkas.ts";
import { buatKlienVerifikasi, type Gagal, type KlienVerifikasi } from "../../lib/verifikasi/klien.ts";
import {
  BATAS_KETERANGAN,
  KODE_LAINNYA,
  KODE_NIK_TIDAK_TERSEDIA,
  LABEL_DOKUMEN,
  LABEL_SEX,
  LABEL_STATUS,
  formatTanggal,
  formatWib,
  labelHubungan,
  nikTermasking,
  type AlasanTolak,
  type Detail,
  type FotoDokumen,
  type ItemAntrean,
} from "../../lib/verifikasi/model.ts";
import { DataDiperbarui, Halaman, UbinKaca } from "../Halaman.tsx";
import { useAntrean } from "../PenyediaAntrean.tsx";
import { LayarTanpaAksesVerifikator } from "./LayarTanpaAksesVerifikator.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface PanelVerifikasiProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienVerifikasi;
}

const KODE_PEMISAHAN_TUGAS = RC.pemisahanTugas;
const KODE_NIK_TERPAKAI = RC.nikTerpakai;
const KODE_SUDAH_DIPUTUSKAN = RC.sudahDiputuskan;

/** Nama dokumen lengkap untuk judul penampil (tampilan saja). */
const LABEL_DOKUMEN_PANJANG: Record<string, string> = { ktp: "KTP", kk: "Kartu Keluarga" };

function dokumen(t: string): string {
  return LABEL_DOKUMEN[t] ?? t.toUpperCase();
}

/**
 * Foto dokumen (ADR-018 butir 3, US-201 AC6). Hanya dari URL unduh bertanda tangan berumur pendek yang
 * diminta eksplisit (E-05 tercatat sebelum URL terbit). URL hanya di memori komponen: tidak ditulis ke
 * storage, tidak dicatat, `referrerPolicy="no-referrer"`, dan dilepas saat kedaluwarsa atau panel ditutup.
 */
function FotoDokumenView({ foto, alt, onKedaluwarsa }: { foto: FotoDokumen; alt: string; onKedaluwarsa: () => void }) {
  const [gagalMuat, setGagalMuat] = useState(false);
  const kedaluwarsa = useRef(onKedaluwarsa);
  kedaluwarsa.current = onKedaluwarsa;
  useEffect(() => {
    const sisa = new Date(foto.expires_at).getTime() - Date.now();
    if (Number.isNaN(sisa) || sisa <= 0) {
      kedaluwarsa.current();
      return;
    }
    const t = setTimeout(() => { kedaluwarsa.current(); }, sisa);
    return () => { clearTimeout(t); };
  }, [foto.expires_at]);
  if (gagalMuat) {
    return (
      <Alert variant="warning" title="Foto tidak dapat dimuat">
        Tautan foto berumur pendek dan mungkin sudah kedaluwarsa. Tampilkan foto lagi.
      </Alert>
    );
  }
  return (
    <img
      className="bo-foto"
      src={foto.url}
      alt={alt}
      referrerPolicy="no-referrer"
      onError={() => { setGagalMuat(true); }}
    />
  );
}

/**
 * Pemilik akun pada pengajuan anggota keluarga (US-201 AC4): bahan pencocokan dengan baris orang tua/wali di KK.
 * Tanpa NIK pemilik akun (KEPUTUSAN-1960). Bila identitas pemilik akun belum disetujui, nama dan tanggal lahirnya
 * baru isian pasien, sehingga diberi catatan.
 */
function PemilikAkun({ pemilik }: { pemilik: NonNullable<Detail["account_owner"]> }) {
  const status = pemilik.identity_status;
  return (
    <section aria-label="Pemilik akun" className="bo-pemilik">
      <h3 className="bo-subjudul">Pemilik akun</h3>
      <dl className="bo-dl">
        <dt>Nama</dt>
        <dd>{pemilik.full_name}</dd>
        <dt>Tanggal lahir</dt>
        <dd>{formatTanggal(pemilik.birth_date)}</dd>
        <dt>Identitas</dt>
        <dd>
          <Badge tone={status === "approved" ? "success" : status === "pending" ? "warning" : "neutral"}>
            {status === null ? "Belum mengajukan" : LABEL_STATUS[status]}
          </Badge>
        </dd>
      </dl>
      {status === "approved" ? null : (
        <p className="bo-bantu">Identitas pemilik akun belum disetujui, jadi nama dan tanggal lahirnya belum terverifikasi.</p>
      )}
    </section>
  );
}

/** Layar antrean verifikasi identitas (wireframe C02, US-201): daftar terlama dulu dan panel detail. */
export function PanelVerifikasi({ csrfToken, klien }: PanelVerifikasiProps) {
  const api = useMemo(() => klien ?? buatKlienVerifikasi(csrfToken), [klien, csrfToken]);
  const { muatUlang: muatUlangHitungan } = useAntrean();
  const [item, setItem] = useState<readonly ItemAntrean[] | null>(null);
  const [berikut, setBerikut] = useState<string | null>(null);
  const [alasan, setAlasan] = useState<readonly AlasanTolak[]>([]);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [bukaId, setBukaId] = useState<string | null>(null);
  const [detail, setDetail] = useState<Detail | null>(null);
  const [galatPanel, setGalatPanel] = useState<Gagal | null>(null);
  const [foto, setFoto] = useState<FotoDokumen | null>(null);
  /** Swafoto memegang KTP (KEPUTUSAN-4007), dibuka bersama foto dokumen bila pengajuan memuatnya. */
  const [swafoto, setSwafoto] = useState<FotoDokumen | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const [kodeAlasan, setKodeAlasan] = useState("");
  const [keterangan, setKeterangan] = useState("");
  const [galatIsian, setGalatIsian] = useState<string | null>(null);
  const [terkunci, setTerkunci] = useState(false);
  /** Jam peramban saat antrean terakhir dimuat ("Data diperbarui", umur pengajuan). */
  const [diperbarui, setDiperbarui] = useState<number | null>(null);
  const uid = useId();

  const tutupPanel = useCallback(() => {
    // Data sensitif (NIK lengkap, URL foto) dibuang dari memori saat panel ditutup.
    setBukaId(null);
    setDetail(null);
    setFoto(null);
    setSwafoto(null);
    setGalatPanel(null);
    setKodeAlasan("");
    setKeterangan("");
    setGalatIsian(null);
    setTerkunci(false);
  }, []);

  const muat = useCallback(
    async (cursor?: string) => {
      const h = await api.antrean(cursor);
      if (!h.ok) {
        setGalat(h);
        if (cursor === undefined) setItem(null);
        return;
      }
      setGalat(null);
      if (cursor === undefined) setDiperbarui(Date.now());
      setItem((lama) => (cursor === undefined || lama === null ? h.data.items : [...lama, ...h.data.items]));
      setBerikut(h.data.hasMore ? h.data.nextCursor : null);
    },
    [api],
  );

  useEffect(() => {
    void muat();
    void api.alasan().then((h) => {
      if (h.ok) setAlasan(h.data);
      else setGalat((g) => g ?? h);
    });
  }, [api, muat]);

  if (galat?.status === 403) return <LayarTanpaAksesVerifikator />;

  const buka = async (id: string) => {
    tutupPanel();
    setInfo(null);
    setBukaId(id);
    setSibuk(true);
    const h = await api.detail(id);
    setSibuk(false);
    if (!h.ok) {
      setGalatPanel(h);
      return;
    }
    setDetail(h.data);
  };

  /** Foto dokumen, dan swafoto bila ada, dibuka berdampingan supaya wajah dapat dicocokkan (setiap pembukaan E-05). */
  const tampilkanFoto = async () => {
    if (bukaId === null) return;
    setSibuk(true);
    const h = await api.fotoUrl(bukaId);
    const s = detail?.has_selfie === true ? await api.swafotoUrl(bukaId) : null;
    setSibuk(false);
    if (!h.ok) {
      setGalatPanel(h);
      return;
    }
    // Swafoto wajib tampil bila disertakan: gagal memuatnya tidak boleh terlihat seperti pengajuan tanpa swafoto,
    // jadi foto KTP juga tidak ditampilkan dan tombol "Tampilkan" tetap ada untuk diulang.
    if (s?.ok === false) {
      setGalatPanel(s);
      return;
    }
    setGalatPanel(null);
    setFoto(h.data);
    setSwafoto(s?.ok === true ? s.data : null);
  };

  /** Galat keputusan: kode 409 punya perilaku khusus; sisanya tampil sebagai pesan di panel. */
  const tanganiGalat = async (g: Gagal) => {
    setGalatPanel(g);
    if (g.kode === KODE_PEMISAHAN_TUGAS) setTerkunci(true);
    if (g.kode === KODE_NIK_TERPAKAI) setKodeAlasan(KODE_NIK_TIDAK_TERSEDIA);
    if (g.kode === KODE_SUDAH_DIPUTUSKAN) {
      setTerkunci(true);
      await muat();
    }
  };

  const setujui = async () => {
    if (bukaId === null) return;
    setSibuk(true);
    const h = await api.setujui(bukaId);
    setSibuk(false);
    if (!h.ok) {
      await tanganiGalat(h);
      return;
    }
    tutupPanel();
    // Pemberitahuan ke pasien (US-201 AC2, US-1001) baru ada di Fase 2: layar tidak menjanjikan pasien sudah diberi tahu.
    setInfo("Pengajuan disetujui. Status baru tampil di aplikasi pasien.");
    muatUlangHitungan();
    await muat();
  };

  const tolak = async () => {
    if (bukaId === null) return;
    if (kodeAlasan === "") {
      setGalatIsian("Pilih alasan untuk menolak.");
      return;
    }
    if (kodeAlasan === KODE_LAINNYA && keterangan.trim() === "") {
      setGalatIsian("Keterangan wajib diisi untuk alasan Lainnya.");
      return;
    }
    setGalatIsian(null);
    setSibuk(true);
    const h = await api.tolak(bukaId, kodeAlasan, keterangan);
    setSibuk(false);
    if (!h.ok) {
      await tanganiGalat(h);
      return;
    }
    tutupPanel();
    setInfo("Pengajuan ditolak. Alasan tampil ke pasien dan pasien dapat mengunggah ulang.");
    muatUlangHitungan();
    await muat();
  };

  const bisaMemutuskan = detail !== null && detail.can_decide && !terkunci;
  const pemisahanTugas = galatPanel?.kode === KODE_PEMISAHAN_TUGAS;
  const sudahDiputuskan = detail !== null && !detail.can_decide && detail.status !== "pending";
  // Pending tetapi can_decide false: alasan pemisahan tugas berbasis NIK staf sengaja tidak dibuka (gagal-tertutup).
  // Satu-satunya alasan yang dibuka: pengajuan dibuat akun ini sendiri (verifikasi ulang dari perbaikan data oleh
  // Petugas PDP, KEPUTUSAN-1912; TD-831).
  const tidakBerwenang = detail !== null && !detail.can_decide && detail.status === "pending";
  const buatanSendiri = tidakBerwenang && detail.requested_by_you;

  // Tampilan (CR-055): umur relatif terhadap pengajuan terlama yang dimuat; posisi dan "Berikutnya" dari daftar yang dimuat.
  const kini = diperbarui ?? 0;
  const daftar = item ?? [];
  const menit = daftar.map((k) => menitSejak(k.submitted_at, kini));
  const terlamaMenit = Math.max(0, ...menit);
  const ringkas = { items: daftar, hasMore: berikut !== null };
  const ktp = daftar.filter((k) => k.document_type === "ktp").length;
  const kk = daftar.filter((k) => k.document_type === "kk").length;
  const posisi = bukaId === null ? -1 : daftar.findIndex((k) => k.identity_verification_request_id === bukaId);
  const selanjutnya = posisi < 0 ? undefined : daftar[posisi + 1];

  const alertAtas = (
    <>
      {info === null ? null : <Alert variant="success" title={info} />}
      {galat === null ? null : (
        <Alert variant="danger" title="Antrean gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
    </>
  );

  if (bukaId !== null) {
    return (
      <Halaman
        judul={detail?.full_name ?? "Pengajuan"}
        remah={
          <>
            <button type="button" className="bo-remah-tombol" onClick={tutupPanel}>
              Antrean verifikasi identitas
            </button>
            <Icon name="chevron_right" size={16} />
            <span>Pengajuan</span>
          </>
        }
        {...(detail === null
          ? {}
          : {
              sub: (
                <>
                  <Badge tone={detail.status === "approved" ? "success" : detail.status === "pending" ? "warning" : "neutral"}>{LABEL_STATUS[detail.status]}</Badge>
                  <span>
                    {detail.is_account_owner ? "Pemilik akun" : "Anggota keluarga"} &middot; {LABEL_DOKUMEN_PANJANG[detail.document_type] ?? dokumen(detail.document_type)}
                    {detail.status === "pending" ? ` · menunggu ${formatLama(menitSejak(detail.submitted_at, kini))}` : null}
                  </span>
                </>
              ),
            })}
        {...(posisi < 0
          ? {}
          : {
              samping: (
                <div className="bo-langkah">
                  <p className="bo-langkah__baris">
                    <span>
                      Pengajuan{" "}
                      <b>
                        {posisi + 1} dari {labelJumlah(ringkas)}
                      </b>
                    </span>
                  </p>
                  <div className="bo-langkah__jalur" aria-hidden="true">
                    <svg viewBox="0 0 100 6" preserveAspectRatio="none" focusable="false">
                      <rect x={0} y={0} height={6} rx={3} width={Math.max(4, Math.round(((posisi + 1) / Math.max(1, daftar.length)) * 100))} />
                    </svg>
                  </div>
                </div>
              ),
            })}
        lembar="polos"
      >
        {alertAtas}
        <div className="bo-verif bo-verif--keputusan">
          <section className="bo-kartu bo-penampil" aria-label="Foto dokumen">
            <div className="bo-penampil__kepala">
              <h2>
                {detail === null
                  ? "Foto dokumen"
                  : `Foto ${LABEL_DOKUMEN_PANJANG[detail.document_type] ?? dokumen(detail.document_type)}${detail.has_selfie ? " dan swafoto" : ""}`}
              </h2>
            </div>
            <div className="bo-penampil__kanvas">
              {detail === null ? (
                galatPanel === null ? <Card loading aria-label="Memuat detail" /> : null
              ) : foto === null ? (
                <Button variant="secondary" loading={sibuk} onClick={() => void tampilkanFoto()}>
                  {detail.has_selfie ? "Tampilkan foto KTP dan swafoto" : "Tampilkan foto dokumen"}
                </Button>
              ) : swafoto === null ? (
                <FotoDokumenView
                  foto={foto}
                  alt={`Foto ${dokumen(detail.document_type)} pengajuan`}
                  onKedaluwarsa={() => { setFoto(null); setSwafoto(null); }}
                />
              ) : (
                <div className="bo-foto-pasangan">
                  <figure>
                    <FotoDokumenView
                      foto={foto}
                      alt={`Foto ${dokumen(detail.document_type)} pengajuan`}
                      onKedaluwarsa={() => { setFoto(null); setSwafoto(null); }}
                    />
                    <figcaption>Foto KTP</figcaption>
                  </figure>
                  <figure>
                    <FotoDokumenView
                      foto={swafoto}
                      alt="Swafoto pasien memegang KTP"
                      onKedaluwarsa={() => { setFoto(null); setSwafoto(null); }}
                    />
                    <figcaption>Swafoto memegang KTP</figcaption>
                  </figure>
                </div>
              )}
            </div>
            <p className="bo-penampil__kaki">
              <Icon name="shield" size={16} />
              Pembukaan foto dicatat di audit log
            </p>
          </section>

          <section aria-label="Detail pengajuan" className="bo-kartu bo-keputusan">
            {detail === null ? null : (
              <section>
                <h2 className="bo-subjudul">Data pengajuan</h2>
                <dl className="bo-dl">
                  <dt>Peran</dt>
                  <dd>{detail.is_account_owner ? "Pemilik akun" : "Anggota keluarga"}</dd>
                  {detail.relationship === null ? null : (
                    <>
                      <dt>Hubungan</dt>
                      <dd>{labelHubungan(detail.relationship)}</dd>
                    </>
                  )}
                  <dt>Dokumen</dt>
                  <dd>{dokumen(detail.document_type)}</dd>
                  {detail.is_account_owner && detail.document_type === "ktp" ? (
                    <>
                      <dt>Swafoto</dt>
                      <dd>
                        <Badge tone={detail.has_selfie ? "success" : "neutral"}>
                          {detail.has_selfie ? "Disertakan" : "Tidak disertakan"}
                        </Badge>
                      </dd>
                    </>
                  ) : null}
                  <dt>Tanggal lahir</dt>
                  <dd>{formatTanggal(detail.birth_date)}</dd>
                  <dt>Jenis kelamin</dt>
                  <dd>{LABEL_SEX[detail.sex] ?? detail.sex}</dd>
                  <dt>NIK</dt>
                  <dd data-testid="nik-lengkap">{detail.nik} (lengkap untuk Verifikator)</dd>
                  <dt>Diajukan</dt>
                  <dd>{formatWib(detail.submitted_at)}</dd>
                  {detail.decided_at === null || detail.decided_at === undefined ? null : (
                    <>
                      <dt>Diputuskan</dt>
                      <dd>{formatWib(detail.decided_at)}</dd>
                    </>
                  )}
                </dl>
                {detail.account_owner === null ? null : (
                  <PemilikAkun pemilik={detail.account_owner} />
                )}
                {detail.has_selfie ? (
                  <p className="bo-cek">
                    <Icon name="shield" size={16} />
                    <span>
                      Pastikan wajah di swafoto sama dengan foto di KTP, dan KTP yang dipegang adalah KTP yang diajukan. Kalau tidak sesuai, tolak dengan alasan Lainnya dan tulis keterangannya.
                    </span>
                  </p>
                ) : detail.is_account_owner && detail.document_type === "ktp" ? (
                  <p className="bo-bantu">
                    Pengajuan tanpa swafoto tetap dapat disetujui untuk layanan biasa. Hasil lab program perusahaan tidak dirilis ke akun ini sampai pasien mengajukan ulang dengan swafoto.
                  </p>
                ) : null}
                {detail.document_type === "kk" ? (
                  <p className="bo-cek">
                    <Icon name="shield" size={16} />
                    <span>
                      {detail.account_owner === null
                        ? "Pastikan pemilik akun tercantum sebagai orang tua atau wali di KK. Kalau tidak tercantum, tolak dengan alasan itu."
                        : "Cocokkan nama dan tanggal lahir pemilik akun di atas dengan baris orang tua atau wali di KK. Kalau tidak tercantum, tolak dengan alasan pemilik akun tidak tercantum di KK."}
                    </span>
                  </p>
                ) : null}
              </section>
            )}
            {galatPanel === null ? null : (
              <section>
                <Alert
                  variant={galatPanel.kode === KODE_NIK_TERPAKAI || galatPanel.kode === KODE_SUDAH_DIPUTUSKAN ? "warning" : "danger"}
                  title={
                    galatPanel.kode === KODE_SUDAH_DIPUTUSKAN
                      ? "Pengajuan sudah diputuskan"
                      : galatPanel.kode === KODE_NIK_TERPAKAI
                        ? "NIK sudah dipakai"
                        : pemisahanTugas
                          ? "Tidak dapat diputuskan"
                          : "Tindakan gagal"
                  }
                >
                  <PesanGalat galat={galatPanel} />
                </Alert>
              </section>
            )}
            {detail === null ? null : sudahDiputuskan ? (
              <section>
                <p className="bo-bantu">Pengajuan ini tidak menunggu keputusan lagi.</p>
                <div className="bo-aksi">
                  <Button variant="text" onClick={tutupPanel}>
                    Tutup
                  </Button>
                </div>
              </section>
            ) : buatanSendiri ? (
              <section>
                <Alert variant="info" title="Pengajuan ini terbuka karena perbaikan data oleh Anda">
                  Anda memperbaiki data diri subjek ini sebagai Petugas PDP, sehingga verifikasi ulangnya harus diputuskan Verifikator lain. Perbaikan
                  dan persetujuannya selalu oleh dua orang berbeda.
                </Alert>
                <div className="bo-aksi">
                  <Button variant="text" onClick={tutupPanel}>
                    Tutup
                  </Button>
                </div>
              </section>
            ) : tidakBerwenang ? (
              <section>
                <p className="bo-bantu">
                  Anda tidak dapat memutuskan pengajuan ini. Bila NIK staf Anda belum terdaftar, minta Super Admin mengisinya di Kelola admin; Verifikator juga tidak dapat memutuskan pengajuan yang terkait dengan dirinya.
                </p>
                <div className="bo-aksi">
                  <Button variant="text" onClick={tutupPanel}>
                    Tutup
                  </Button>
                </div>
              </section>
            ) : bisaMemutuskan ? (
              <>
                <section className="bo-setuju">
                  <Button variant="primary" loading={sibuk} disabled={galatPanel?.kode === KODE_NIK_TERPAKAI || (detail.has_selfie && swafoto === null)} onClick={() => void setujui()}>
                    <Icon name="shield" size={18} />
                    Setujui
                  </Button>
                </section>
                <section className="bo-form">
                  <h3 className="bo-subjudul">Atau tolak</h3>
                  <div className="rs-field">
                    <label className="rs-field__label" htmlFor={`${uid}-alasan`}>
                      Alasan penolakan
                    </label>
                    <select
                      id={`${uid}-alasan`}
                      className="rs-field__input"
                      value={kodeAlasan}
                      onChange={(e) => { setKodeAlasan(e.target.value); setGalatIsian(null); }}
                    >
                      <option value="">Pilih alasan</option>
                      {alasan.map((a) => (
                        <option key={a.code} value={a.code}>
                          {a.label}
                        </option>
                      ))}
                    </select>
                  </div>
                  <div className="rs-field">
                    <label className="rs-field__label" htmlFor={`${uid}-ket`}>
                      Keterangan tambahan (opsional, tampil ke pasien; wajib untuk Lainnya)
                    </label>
                    <textarea
                      id={`${uid}-ket`}
                      className="rs-field__input bo-textarea"
                      rows={3}
                      maxLength={BATAS_KETERANGAN}
                      value={keterangan}
                      onChange={(e) => { setKeterangan(e.target.value); setGalatIsian(null); }}
                    />
                  </div>
                  {galatIsian === null ? null : (
                    <p role="alert" className="rs-field__error">
                      <span aria-hidden="true" className="rs-field__error-icon">!</span>
                      <span>{galatIsian}</span>
                    </p>
                  )}
                  <div className="bo-aksi">
                    <Button variant="destructive" loading={sibuk} onClick={() => void tolak()}>
                      Tolak
                    </Button>
                    <span className="bo-grow" />
                    <Button variant="text" onClick={tutupPanel}>
                      Tutup
                    </Button>
                  </div>
                </section>
              </>
            ) : (
              <section>
                <div className="bo-aksi">
                  <Button variant="text" onClick={tutupPanel}>
                    Tutup
                  </Button>
                </div>
              </section>
            )}
            {detail === null && galatPanel !== null ? (
              <section>
                <div className="bo-aksi">
                  <Button variant="text" onClick={tutupPanel}>
                    Tutup
                  </Button>
                </div>
              </section>
            ) : null}
            {selanjutnya === undefined ? null : (
              <button type="button" className="bo-berikut" disabled={sibuk} onClick={() => void buka(selanjutnya.identity_verification_request_id)}>
                <Icon name="arrow_forward" size={16} />
                <span>
                  Berikutnya: <b>{selanjutnya.full_name}</b>
                </span>
                <span className={selanjutnya.document_type === "kk" ? "bo-dok bo-dok--kk" : "bo-dok"}>{dokumen(selanjutnya.document_type)}</span>
                <span className="bo-grow" />
                <span className="bo-angka">{formatLama(menitSejak(selanjutnya.submitted_at, kini))}</span>
              </button>
            )}
          </section>
        </div>
      </Halaman>
    );
  }

  return (
    <Halaman
      judul="Antrean verifikasi identitas"
      remah={
        <>
          <span>Verifikasi</span>
          {diperbarui === null ? null : (
            <>
              <Icon name="chevron_right" size={16} />
              <DataDiperbarui jam={jamWib(new Date(diperbarui))} />
            </>
          )}
        </>
      }
      bantu="Urut dari pengajuan terlama. NIK di daftar termasking; NIK lengkap hanya di panel detail dan pembukaannya dicatat. Semua waktu dalam WIB."
      {...(item === null || item.length === 0
        ? {}
        : {
            samping: (
              <>
                <UbinKaca label="Menunggu">{labelJumlah(ringkas)}</UbinKaca>
                <UbinKaca label="Terlama">{formatLama(terlamaMenit)}</UbinKaca>
                {berikut === null ? (
                  <UbinKaca label="Dokumen" lebar>
                    {ktp}
                    <span>KTP</span> {kk}
                    <span>KK</span>
                  </UbinKaca>
                ) : null}
              </>
            ),
          })}
    >
      {alertAtas}
      <section aria-label="Antrean">
        {item === null && galat === null ? (
          <Card loading aria-label="Memuat antrean" />
        ) : item !== null && item.length === 0 ? (
          <Card>
            <h2>Antrean kosong</h2>
            <p>Tidak ada pengajuan yang menunggu verifikasi.</p>
          </Card>
        ) : item === null ? null : (
          <div className="bo-tabel-bungkus">
            <table className="bo-tabel bo-tabel--kartu">
              <caption className="bo-sr">Antrean verifikasi identitas</caption>
              <thead>
                <tr>
                  <th scope="col">Menunggu</th>
                  <th scope="col">Nama</th>
                  <th scope="col">Peran</th>
                  <th scope="col">Dokumen</th>
                  <th scope="col">NIK</th>
                  <th scope="col">Diajukan (WIB)</th>
                  <th scope="col">
                    <span className="bo-sr">Aksi</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {item.map((k, i) => {
                  const m = menit[i] ?? 0;
                  return (
                    <tr key={k.identity_verification_request_id}>
                      <td className="bo-sel-umur">
                        <CincinUmur persen={persenUmur(m, terlamaMenit)} label={formatLama(m)} />
                      </td>
                      <th scope="row" className="bo-sel-nama">
                        {k.full_name}
                      </th>
                      <td className="bo-sel-peran">{k.is_account_owner ? "Pemilik akun" : "Anggota keluarga"}</td>
                      <td className="bo-sel-dok">
                        <span className={k.document_type === "kk" ? "bo-dok bo-dok--kk" : "bo-dok"}>{dokumen(k.document_type)}</span>
                      </td>
                      <td className="bo-sel-nik bo-angka">{nikTermasking(k.nik_last4)}</td>
                      <td className="bo-sel-waktu bo-angka bo-sub-sel">{formatWib(k.submitted_at)}</td>
                      <td className="bo-sel-aksi bo-kanan">
                        <button type="button" className="bo-tautan-baris" disabled={sibuk} onClick={() => void buka(k.identity_verification_request_id)}>
                          Periksa
                          <span className="bo-sr"> pengajuan {k.full_name}</span>
                          <Icon name="chevron_right" size={16} />
                        </button>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
            <div className="bo-kaki-tabel">
              <span>
                Menampilkan {item.length}
                {berikut === null ? "" : "+"} pengajuan &middot; cincin = lama menunggu dibanding pengajuan terlama
              </span>
              {berikut === null ? null : (
                <Button variant="secondary" onClick={() => void muat(berikut)}>
                  Muat lebih banyak
                </Button>
              )}
            </div>
          </div>
        )}
      </section>
    </Halaman>
  );
}

/** Cincin umur (SVG, tanpa gaya sebaris): busur zamrud sebanding lama menunggu terhadap pengajuan terlama. */
function CincinUmur({ persen, label }: { persen: number; label: string }) {
  const keliling = 2 * Math.PI * 8;
  return (
    <span className="bo-cincin">
      <svg viewBox="0 0 22 22" aria-hidden="true" focusable="false">
        <circle className="bo-cincin__jalur" cx={11} cy={11} r={8} />
        <circle className="bo-cincin__isi" cx={11} cy={11} r={8} strokeDasharray={`${String((persen / 100) * keliling)} ${String(keliling)}`} />
      </svg>
      {label}
    </span>
  );
}
