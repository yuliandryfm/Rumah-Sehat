"use client";

import { RC } from "@rs/api-client";
import { Alert, Button, Skeleton } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Gagal } from "../../lib/hr/klien.ts";
import {
  buatKlienPemulihan,
  perluMasukUlang,
  type DaftarPemulihan,
  type KlienPemulihan,
  type PermintaanRekan,
} from "../../lib/pemulihan/klien.ts";
import { TEKS, URL_MASUK_ULANG, dapatDikonfirmasi, judulPanelKonfirmasi } from "../../lib/pemulihan/model.ts";
import {
  ambilNiat,
  hapusNiat,
  penyimpananSesi,
  simpanNiat,
  type JawabanRekan,
  type PenyimpananNiat,
} from "../../lib/pemulihan/niat.ts";
import { GalatAkses, adalahGalatAkses } from "../hr/GalatAkses.tsx";
import { KartuRekan, type AksiKartu } from "./KartuRekan.tsx";
import { PermintaanSaya } from "./PermintaanSaya.tsx";

export interface HalamanPemulihanProps {
  readonly csrfToken: string;
  /** Hash subjek sesi saat ini, dihitung server (pengikat niat, C-3, KEPUTUSAN-1083). */
  readonly subjek: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPemulihan;
  readonly arahkan?: (url: string) => void;
  readonly penyimpanan?: PenyimpananNiat | null;
  readonly sekarang?: () => number;
}

interface Target {
  readonly aksi: AksiKartu;
  readonly permintaan: PermintaanRekan;
}

interface MasukUlang {
  readonly permintaan: PermintaanRekan;
  readonly jawaban: JawabanRekan;
}

const arahkanBawaan = (url: string): void => {
  window.location.assign(url);
};

/**
 * "Permintaan pemulihan rekan" (`/kelola-hr/pemulihan-akses`, rancangan K-01, §3.3, wireframe K02-4; ADR-032 7.3 J1).
 * Instruksi verbatim ADR di atas daftar. Konfirmasi, tolak, dan batal lewat panel sebaris. Jawaban rekan butuh
 * autentikasi ulang: `401 2008` membuka panel "Masuk ulang" tanpa navigasi otomatis (sesi tetap ada, KEPUTUSAN-1040).
 * Tombol "Masuk ulang" menyimpan niat ke `sessionStorage` (terikat hash subjek) lalu membuka login ulang. Sesudah
 * kembali, niat yang sah hanya membuka panel dengan pilihan terisi; POST hanya sesudah HR menekan tombol lagi
 * (K-04). Halaman tidak membaca query (`?jawab=` diabaikan) dan tidak membuka jendela lain (S-07).
 */
export function HalamanPemulihan({ csrfToken, subjek, klien, arahkan = arahkanBawaan, penyimpanan, sekarang = Date.now }: HalamanPemulihanProps) {
  const simpan = useMemo(() => (penyimpanan === undefined ? penyimpananSesi() : penyimpanan), [penyimpanan]);
  const api = useMemo(() => klien ?? buatKlienPemulihan(csrfToken, { penyimpanan: simpan }), [klien, csrfToken, simpan]);
  const [daftar, setDaftar] = useState<DaftarPemulihan | null>(null);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [galatAkses, setGalatAkses] = useState<Gagal | null>(null);
  const [pesanGalat, setPesanGalat] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [target, setTarget] = useState<Target | null>(null);
  const [masukUlang, setMasukUlang] = useState<MasukUlang | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const niatDiproses = useRef(false);
  const refPanel = useRef<HTMLDivElement>(null);
  const pemicu = useRef<HTMLElement | null>(null);

  const muat = useCallback(async () => {
    const h = await api.daftar();
    if (!h.ok) {
      setGalatMuat(h);
      if (!niatDiproses.current) {
        niatDiproses.current = true;
        hapusNiat(simpan);
      }
      return;
    }
    setDaftar(h.data);
    setGalatMuat(null);
    if (niatDiproses.current) return;
    niatDiproses.current = true;
    // Niat dibaca sekali dan selalu dihapus; hanya niat sah milik subjek ini untuk permintaan yang masih menunggu
    // jawabannya yang membuka panel. Tidak ada POST di sini.
    const niat = ambilNiat(simpan, subjek, sekarang());
    if (niat === null) return;
    const p = h.data.awaiting_my_response.find((x) => x.request_id === niat.request_id);
    if (p === undefined) return;
    if (niat.response === "confirm" && !dapatDikonfirmasi(p.status)) return;
    setTarget({ aksi: niat.response, permintaan: p });
  }, [api, simpan, subjek, sekarang]);

  useEffect(() => {
    void muat();
  }, [muat]);

  useEffect(() => {
    if (target !== null || masukUlang !== null) refPanel.current?.focus();
  }, [target, masukUlang]);

  if (adalahGalatAkses(galatMuat)) return <GalatAkses galat={galatMuat} arahkan={arahkan} />;
  if (adalahGalatAkses(galatAkses)) return <GalatAkses galat={galatAkses} arahkan={arahkan} />;

  const mulai = (aksi: AksiKartu, permintaan: PermintaanRekan, el: HTMLElement) => {
    pemicu.current = el;
    setInfo(null);
    setPesanGalat(null);
    setMasukUlang(null);
    setTarget({ aksi, permintaan });
  };
  const tutup = () => {
    setTarget(null);
    setMasukUlang(null);
    pemicu.current?.focus();
  };
  const kirim = async () => {
    if (target === null || sibuk) return;
    const { aksi, permintaan } = target;
    setSibuk(true);
    const h = aksi === "batal" ? await api.batalkan(permintaan.request_id) : await api.jawab(permintaan.request_id, aksi);
    setSibuk(false);
    setTarget(null);
    if (h.ok) {
      hapusNiat(simpan);
      setInfo(aksi === "batal" ? TEKS.permintaanDibatalkan : TEKS.jawabanTercatat);
      await muat();
      return;
    }
    if (aksi !== "batal" && perluMasukUlang(h)) {
      setMasukUlang({ permintaan, jawaban: aksi });
      return;
    }
    if (adalahGalatAkses(h)) {
      setGalatAkses(h);
      return;
    }
    setPesanGalat(h.pesan);
    if (h.kode === RC.konflikStatus || h.status === 404) {
      hapusNiat(simpan);
      await muat();
    }
  };
  const bukaMasukUlang = () => {
    if (masukUlang === null) return;
    simpanNiat(simpan, { request_id: masukUlang.permintaan.request_id, response: masukUlang.jawaban, subjek }, sekarang());
    arahkan(URL_MASUK_ULANG);
  };
  const selesaiMilik = async (h: { readonly ok: true; readonly pesan: string } | Gagal) => {
    if (h.ok) {
      setPesanGalat(null);
      setInfo(h.pesan);
    } else if (adalahGalatAkses(h)) {
      setGalatAkses(h);
      return;
    } else {
      setInfo(null);
      setPesanGalat(h.pesan);
    }
    await muat();
  };

  const panelUntuk = (p: PermintaanRekan) => {
    if (masukUlang?.permintaan.request_id === p.request_id) {
      return (
        <div ref={refPanel} tabIndex={-1} role="group" aria-label={TEKS.masukUlang} className="kp-konfirmasi">
          <p>{TEKS.penjelasanMasukUlang}</p>
          <p className="kp-kecil">{TEKS.bantuanMasukUlang}</p>
          <div className="kp-baris-aksi">
            <Button variant="secondary" onClick={tutup}>
              Batal
            </Button>
            <Button variant="primary" onClick={bukaMasukUlang}>
              {TEKS.masukUlang}
            </Button>
          </div>
        </div>
      );
    }
    if (target?.permintaan.request_id !== p.request_id) return null;
    const idJudul = `judul-panel-${p.request_id}`;
    const isi =
      target.aksi === "confirm"
        ? { judul: judulPanelKonfirmasi(p.requester), dampak: null, tombol: TEKS.yaKonfirmasi, varian: "primary" as const }
        : target.aksi === "reject"
          ? { judul: TEKS.judulPanelTolak, dampak: TEKS.dampakTolak, tombol: TEKS.yaTolak, varian: "destructive" as const }
          : { judul: TEKS.judulPanelBatal, dampak: null, tombol: TEKS.yaBatalkan, varian: "destructive" as const };
    return (
      <div ref={refPanel} tabIndex={-1} role="group" aria-labelledby={idJudul} className="kp-konfirmasi">
        <h4 id={idJudul}>{isi.judul}</h4>
        {isi.dampak === null ? null : <p>{isi.dampak}</p>}
        <div className="kp-baris-aksi">
          <Button variant="secondary" onClick={tutup} disabled={sibuk}>
            Batal
          </Button>
          <Button variant={isi.varian} loading={sibuk} onClick={() => void kirim()}>
            {isi.tombol}
          </Button>
        </div>
      </div>
    );
  };

  const kosong =
    daftar !== null &&
    daftar.awaiting_my_response.length === 0 &&
    daftar.confirmed_by_me.length === 0 &&
    daftar.my_open_requests.length === 0;

  return (
    <div className="kp-bagian">
      <h1>{TEKS.judulHalaman}</h1>
      <Alert variant="warning" title={TEKS.instruksiJ1} />
      {info === null ? null : <Alert variant="success" title={info} />}
      {pesanGalat === null ? null : (
        <Alert variant="danger" title="Permintaan tidak dapat diproses">
          {pesanGalat}
        </Alert>
      )}
      {galatMuat === null ? null : (
        <Alert variant="danger" title="Daftar permintaan tidak dapat dimuat">
          {galatMuat.pesan}
        </Alert>
      )}
      {daftar === null && galatMuat === null ? <Skeleton lines={3} /> : null}
      {kosong ? (
        <div className="kp-kosong">
          <p>{TEKS.kosong}</p>
          <Link className="rs-btn rs-btn--secondary" href="/kelola-hr" prefetch={false}>
            {TEKS.kembaliTimHr}
          </Link>
        </div>
      ) : null}
      {daftar === null || daftar.awaiting_my_response.length === 0 ? null : (
        <section aria-labelledby="judul-menunggu">
          <h2 id="judul-menunggu">{TEKS.judulMenunggu}</h2>
          <ul className="kp-daftar-pemulihan">
            {daftar.awaiting_my_response.map((p) => (
              <KartuRekan key={p.request_id} permintaan={p} mode="menunggu" onAksi={(a, el) => { mulai(a, p, el); }}>
                {panelUntuk(p)}
              </KartuRekan>
            ))}
          </ul>
        </section>
      )}
      {daftar === null || daftar.confirmed_by_me.length === 0 ? null : (
        <section aria-labelledby="judul-dikonfirmasi">
          <h2 id="judul-dikonfirmasi">{TEKS.judulDikonfirmasi}</h2>
          <ul className="kp-daftar-pemulihan">
            {daftar.confirmed_by_me.map((p) => (
              <KartuRekan key={p.request_id} permintaan={p} mode="dikonfirmasi" onAksi={(a, el) => { mulai(a, p, el); }}>
                {panelUntuk(p)}
              </KartuRekan>
            ))}
          </ul>
        </section>
      )}
      {daftar === null || daftar.my_open_requests.length === 0 ? null : (
        <section aria-labelledby="judul-milik">
          <h2 id="judul-milik">{TEKS.judulMilikSaya}</h2>
          {daftar.my_open_requests.map((p) => (
            <PermintaanSaya key={p.request_id} permintaan={p} api={api} onSelesai={(h) => void selesaiMilik(h)} />
          ))}
        </section>
      )}
    </div>
  );
}
