<#import "template.ftl" as layout>
<#import "rs-ikon.ftl" as ikon>
<#import "passkeys.ftl" as passkeys>
<#-- Halaman masuk Back Office, langkah 1 (email kantor dan password), realm `admin` (CR-055 paket 2, arah 4 hijau).
     Rancangan arah 4 hijau hanya menggambar langkah 2 (kode autentikator); langkah 1 memakai kartu, penanda langkah, dan
     catatan yang sama, dengan teks langkah 1 dari mockup putaran yang sama (arah 1 dan 3: "Masuk staf internal",
     "Email kantor", "Lupa password?", "Lanjut"). Penyimpangan ini dicatat di laporan task.
     Dipertahankan dari login.ftl tema ruang-sehat (UP-73 opsi B, US-103 AC2, TD-16): semua kegagalan login memakai
     SATU blok galat #kc-login-error (role=alert) dengan struktur identik, tanpa galat per isian dan tanpa
     aria-invalid; keterkaitan galat dengan isian lewat aria-describedby. Id formulir/isian/tombol sama dengan bawaan
     Keycloak (kc-form-login, username, password, credentialId, kc-login). Tanpa skrip sebaris: tampil/sembunyi
     password memakai modul bawaan passwordVisibility.js lewat data-password-toggle. -->
<@layout.registrationLayout displayMessage=false rsLangkah=1; section>
<!-- template: login.ftl (ruang-sehat-admin) -->
    <#if section = "header">
        ${msg("rsMasukJudul")}
    <#elseif section = "rsIntro">
        <p class="rs-bo-bantuan">${msg("rsMasukBantuan")}</p>
    <#elseif section = "form">
        <#assign rsGagal = messagesPerField.existsError('username','password') || (message?has_content && message.type == 'error')>
        <div id="kc-login-feedback">
            <#if rsGagal>
                <div id="kc-login-error" class="rs-bo-umpan rs-bo-umpan--galat" role="alert">
                    <p class="kc-feedback-text">${msg("rsLoginGagal")}</p>
                </div>
            <#elseif message?has_content>
                <div id="kc-login-notice" class="rs-bo-umpan rs-bo-umpan--${message.type}" role="status">
                    <p class="kc-notice-text">${message.summary}</p>
                </div>
            </#if>
        </div>
        <#if realm.password>
            <form id="kc-form-login" class="rs-bo-form" action="${url.loginAction}" method="post" novalidate="novalidate">
                <#if !usernameHidden??>
                    <div class="rs-bo-field">
                        <label for="username" class="rs-bo-label-isian">${msg("rsLabelEmail")}</label>
                        <input id="username" name="username" type="email" class="rs-bo-input" autocomplete="${(enableWebAuthnConditionalUI?has_content)?then('username webauthn', 'username')}" required autofocus value="${(login.username!'')}"<#if rsGagal> aria-describedby="kc-login-error"</#if>>
                    </div>
                </#if>
                <div class="rs-bo-field">
                    <div class="rs-bo-label-baris">
                        <label for="password" class="rs-bo-label-isian">${msg("password")}</label>
                        <#if realm.resetPasswordAllowed>
                            <a id="kc-forgot-password" href="${url.loginResetCredentialsUrl}" class="rs-bo-tautan">${msg("doForgotPassword")}</a>
                        </#if>
                    </div>
                    <div class="rs-bo-sandi">
                        <input id="password" name="password" type="password" class="rs-bo-input" autocomplete="current-password" required<#if usernameHidden??> autofocus</#if><#if rsGagal> aria-describedby="kc-login-error"</#if>>
                        <button type="button" id="password-show-password" class="rs-bo-intip" aria-label="${msg("showPassword")}" aria-controls="password" data-password-toggle
                                data-icon-show="rs-bo-mata rs-bo-mata--tampil" data-icon-hide="rs-bo-mata rs-bo-mata--sembunyi"
                                data-label-show="${msg("showPassword")}" data-label-hide="${msg("hidePassword")}"><span class="rs-bo-mata rs-bo-mata--tampil" aria-hidden="true"></span></button>
                    </div>
                </div>

                <#if realm.rememberMe && !usernameHidden??>
                    <label for="rememberMe" class="rs-bo-ingat">
                        <input id="rememberMe" name="rememberMe" type="checkbox"<#if login.rememberMe??> checked</#if>>
                        <span>${msg("rememberMe")}</span>
                    </label>
                </#if>

                <input type="hidden" id="id-hidden-input" name="credentialId" <#if auth.selectedCredential?has_content>value="${auth.selectedCredential}"</#if>/>
                <button id="kc-login" name="login" type="submit" class="rs-bo-tombol rs-bo-tombol--utama">
                    <span>${msg("rsTombolLanjut")}</span>
                    <@ikon.garis name="panah" />
                </button>
            </form>
        </#if>
        <@passkeys.conditionalUIData />
    <#elseif section = "rsCatatan">
        <p class="rs-bo-catat"><@ikon.garis name="perisai" /><span>${msg("rsCatatanMasuk")}</span></p>
    </#if>
</@layout.registrationLayout>
