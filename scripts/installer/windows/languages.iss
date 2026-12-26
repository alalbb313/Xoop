; Keep this include and the .isl overlays in UTF-8 with a BOM for Inno 6.3.
; The first language is the default when Windows has no matching UI language.
; Prefer the compiler's translations. Where unavailable, layer our own Xoop
; strings over Default.isl so uncommon errors still show Inno's full details.
[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseSimplified.isl")
Name: "zhCN"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
#else
Name: "zhCN"; MessagesFile: "compiler:Default.isl,installer\windows\zhCN.isl"
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseTraditional.isl")
Name: "zhTW"; MessagesFile: "compiler:Languages\ChineseTraditional.isl"
#else
Name: "zhTW"; MessagesFile: "compiler:Default.isl,installer\windows\zhTW.isl"
#endif
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"
Name: "ko"; MessagesFile: "compiler:Languages\Korean.isl"
Name: "de"; MessagesFile: "compiler:Languages\German.isl"
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "ptBR"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "it"; MessagesFile: "compiler:Languages\Italian.isl"
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "nl"; MessagesFile: "compiler:Languages\Dutch.isl"
Name: "pl"; MessagesFile: "compiler:Languages\Polish.isl"
Name: "tr"; MessagesFile: "compiler:Languages\Turkish.isl"
#if FileExists(AddBackslash(CompilerPath) + "Languages\Arabic.isl")
Name: "ar"; MessagesFile: "compiler:Languages\Arabic.isl"
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\Thai.isl")
Name: "th"; MessagesFile: "compiler:Languages\Thai.isl"
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\Hindi.isl")
Name: "hi"; MessagesFile: "compiler:Languages\Hindi.isl"
#else
Name: "hi"; MessagesFile: "compiler:Default.isl,installer\windows\hi.isl"
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\Indonesian.isl")
Name: "id"; MessagesFile: "compiler:Languages\Indonesian.isl"
#else
Name: "id"; MessagesFile: "compiler:Default.isl,installer\windows\id.isl"
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\Vietnamese.isl")
Name: "vi"; MessagesFile: "compiler:Languages\Vietnamese.isl"
#else
Name: "vi"; MessagesFile: "compiler:Default.isl,installer\windows\vi.isl"
#endif

; Inno appends ClickNext and ClickFinish as separate paragraphs on the
; welcome and completion pages. Keep the restart and partial-removal
; paths distinct from the normal success dialog.
[Messages]
en.WelcomeLabel1=Welcome to Xoop
en.WelcomeLabel2=Arrange windows with the radial menu, capture a region or record your screen.
en.ClickNext=Xoop {#XoopVersion} will be installed for your Windows account.
en.WizardInstalling=Installing Xoop
en.InstallingLabel=Your existing settings will be kept.
en.FinishedHeadingLabel=Xoop is ready
en.FinishedLabel=Open Xoop from the Start menu.
en.ClickFinish=By default, hold left Shift + left Win to open the radial menu.
en.ConfirmUninstall=Uninstall %1 and remove its shortcuts?%n%nYour settings and personal files will be kept.
en.WizardUninstalling=Uninstalling Xoop
en.UninstallStatusLabel=Your %1 settings and personal files will be kept.
en.StatusUninstalling=Removing %1 and its shortcuts…
en.UninstalledAll=%1 has been uninstalled.%n%nYour settings and personal files were kept.
en.UninstalledMost=Some %1 components could not be removed.%n%nYour settings and personal files were kept.
en.UninstalledAndNeedsRestart=Windows needs to restart to finish uninstalling %1.%n%nRestart now?

zhCN.WelcomeLabel1=欢迎使用 Xoop
zhCN.WelcomeLabel2=用环形菜单排列窗口，随时截图或录屏。
zhCN.ClickNext=Xoop {#XoopVersion} 将安装到当前 Windows 账户。
zhCN.WizardInstalling=正在安装 Xoop
zhCN.InstallingLabel=升级时将保留已有设置。
zhCN.FinishedHeadingLabel=Xoop 已安装
zhCN.FinishedLabel=你可以从「开始」菜单打开 Xoop。
zhCN.ClickFinish=默认按住左 Shift + 左 Win 即可呼出环形菜单。
zhCN.ConfirmUninstall=要卸载 %1 并移除快捷方式吗？%n%n你的设置和个人文件会保留。
zhCN.WizardUninstalling=正在卸载 Xoop
zhCN.UninstallStatusLabel=你的 %1 设置和个人文件会保留。
zhCN.StatusUninstalling=正在移除 %1 和快捷方式…
zhCN.UninstalledAll=已卸载 %1。%n%n你的设置和个人文件已保留。
zhCN.UninstalledMost=部分 %1 组件未能移除。%n%n你的设置和个人文件已保留。
zhCN.UninstalledAndNeedsRestart=需要重启 Windows 才能完成 %1 的卸载。%n%n要立即重启吗？

zhTW.WelcomeLabel1=歡迎使用 Xoop
zhTW.WelcomeLabel2=用環形選單排列視窗，隨時擷取或錄製螢幕畫面。
zhTW.ClickNext=Xoop {#XoopVersion} 將安裝到目前的 Windows 帳戶。
zhTW.WizardInstalling=正在安裝 Xoop
zhTW.InstallingLabel=升級時會保留原有設定。
zhTW.FinishedHeadingLabel=Xoop 已安裝
zhTW.FinishedLabel=你可以從「開始」功能表開啟 Xoop。
zhTW.ClickFinish=預設按住左 Shift + 左 Win 即可叫出環形選單。
zhTW.ConfirmUninstall=要解除安裝 %1 並移除捷徑嗎？%n%n你的設定和個人檔案會保留。
zhTW.WizardUninstalling=正在解除安裝 Xoop
zhTW.UninstallStatusLabel=你的 %1 設定和個人檔案會保留。
zhTW.StatusUninstalling=正在移除 %1 和捷徑…
zhTW.UninstalledAll=已解除安裝 %1。%n%n你的設定和個人檔案已保留。
zhTW.UninstalledMost=部分 %1 元件無法移除。%n%n你的設定和個人檔案已保留。
zhTW.UninstalledAndNeedsRestart=需要重新啟動 Windows 才能完成 %1 的解除安裝。%n%n要立即重新啟動嗎？

ja.WelcomeLabel1=Xoop へようこそ
ja.WelcomeLabel2=リングメニューでウィンドウを整列したり、画面を撮影・録画したりできます。
ja.ClickNext=Xoop {#XoopVersion} を現在の Windows アカウントにインストールします。
ja.WizardInstalling=Xoop をインストール中
ja.InstallingLabel=既存の設定は保持されます。
ja.FinishedHeadingLabel=Xoop の準備ができました
ja.FinishedLabel=スタートメニューから Xoop を開けます。
ja.ClickFinish=初期設定では、左 Shift + 左 Win を長押しするとリングメニューが開きます。
ja.ConfirmUninstall=%1 をアンインストールし、ショートカットを削除しますか？%n%n設定と個人用ファイルは保持されます。
ja.WizardUninstalling=Xoop をアンインストール中
ja.UninstallStatusLabel=%1 の設定と個人用ファイルは保持されます。
ja.StatusUninstalling=%1 とショートカットを削除しています…
ja.UninstalledAll=%1 をアンインストールしました。%n%n設定と個人用ファイルは保持されています。
ja.UninstalledMost=%1 の一部の項目は削除できませんでした。%n%n設定と個人用ファイルは保持されています。
ja.UninstalledAndNeedsRestart=%1 のアンインストールを完了するには Windows の再起動が必要です。%n%n今すぐ再起動しますか？

ko.WelcomeLabel1=Xoop에 오신 것을 환영합니다
ko.WelcomeLabel2=원형 메뉴로 창을 정렬하고 화면을 캡처하거나 녹화하세요.
ko.ClickNext=현재 Windows 계정에 Xoop {#XoopVersion} 버전을 설치합니다.
ko.WizardInstalling=Xoop 설치 중
ko.InstallingLabel=기존 설정은 유지됩니다.
ko.FinishedHeadingLabel=Xoop 설치 완료
ko.FinishedLabel=시작 메뉴에서 Xoop을 열 수 있습니다.
ko.ClickFinish=기본 설정에서는 왼쪽 Shift + 왼쪽 Win을 길게 누르면 원형 메뉴가 열립니다.
ko.ConfirmUninstall=%1 및 바로 가기를 제거할까요?%n%n설정과 개인 파일은 유지됩니다.
ko.WizardUninstalling=Xoop 제거 중
ko.UninstallStatusLabel=%1 설정과 개인 파일은 유지됩니다.
ko.StatusUninstalling=%1 및 바로 가기를 제거하는 중…
ko.UninstalledAll=%1 제거가 완료되었습니다.%n%n설정과 개인 파일이 유지되었습니다.
ko.UninstalledMost=일부 %1 구성 요소를 제거하지 못했습니다.%n%n설정과 개인 파일이 유지되었습니다.
ko.UninstalledAndNeedsRestart=%1 제거를 마치려면 Windows를 다시 시작해야 합니다.%n%n지금 다시 시작할까요?

de.WelcomeLabel1=Willkommen bei Xoop
de.WelcomeLabel2=Ordnen Sie Fenster mit dem Ringmenü an und erstellen Sie Screenshots oder Bildschirmaufnahmen.
de.ClickNext=Xoop {#XoopVersion} wird für Ihr Windows-Konto installiert.
de.WizardInstalling=Xoop wird installiert
de.InstallingLabel=Ihre bisherigen Einstellungen bleiben erhalten.
de.FinishedHeadingLabel=Xoop ist bereit
de.FinishedLabel=Sie können Xoop über das Startmenü öffnen.
de.ClickFinish=Standardmäßig öffnet sich das Ringmenü, wenn Sie die linke Umschalttaste und die linke Windows-Taste gedrückt halten.
de.ConfirmUninstall=%1 und seine Verknüpfungen entfernen?%n%nIhre Einstellungen und persönlichen Dateien bleiben erhalten.
de.WizardUninstalling=Xoop wird deinstalliert
de.UninstallStatusLabel=Ihre Einstellungen für %1 und Ihre persönlichen Dateien bleiben erhalten.
de.StatusUninstalling=%1 und die Verknüpfungen werden entfernt…
de.UninstalledAll=%1 wurde deinstalliert.%n%nIhre Einstellungen und persönlichen Dateien wurden beibehalten.
de.UninstalledMost=Einige Komponenten von %1 konnten nicht entfernt werden.%n%nIhre Einstellungen und persönlichen Dateien wurden beibehalten.
de.UninstalledAndNeedsRestart=Zum Abschluss der Deinstallation von %1 muss Windows neu gestartet werden.%n%nJetzt neu starten?

fr.WelcomeLabel1=Bienvenue dans Xoop
fr.WelcomeLabel2=Organisez vos fenêtres avec le menu radial et réalisez des captures ou des enregistrements d’écran.
fr.ClickNext=Xoop {#XoopVersion} sera installé pour votre compte Windows.
fr.WizardInstalling=Installation de Xoop
fr.InstallingLabel=Vos réglages actuels seront conservés.
fr.FinishedHeadingLabel=Xoop est prêt
fr.FinishedLabel=Vous pouvez ouvrir Xoop depuis le menu Démarrer.
fr.ClickFinish=Par défaut, maintenez les touches Maj gauche + Win gauche pour ouvrir le menu radial.
fr.ConfirmUninstall=Désinstaller %1 et supprimer ses raccourcis ?%n%nVos réglages et fichiers personnels seront conservés.
fr.WizardUninstalling=Désinstallation de Xoop
fr.UninstallStatusLabel=Vos réglages de %1 et vos fichiers personnels seront conservés.
fr.StatusUninstalling=Suppression de %1 et de ses raccourcis…
fr.UninstalledAll=%1 a été désinstallé.%n%nVos réglages et fichiers personnels ont été conservés.
fr.UninstalledMost=Certains composants de %1 n’ont pas pu être supprimés.%n%nVos réglages et fichiers personnels ont été conservés.
fr.UninstalledAndNeedsRestart=Windows doit redémarrer pour terminer la désinstallation de %1.%n%nRedémarrer maintenant ?

es.WelcomeLabel1=Te damos la bienvenida a Xoop
es.WelcomeLabel2=Organiza las ventanas con el menú radial y captura o graba la pantalla.
es.ClickNext=Xoop {#XoopVersion} se instalará en tu cuenta de Windows.
es.WizardInstalling=Instalando Xoop
es.InstallingLabel=Se conservarán tus ajustes actuales.
es.FinishedHeadingLabel=Xoop está listo
es.FinishedLabel=Puedes abrir Xoop desde el menú Inicio.
es.ClickFinish=De forma predeterminada, mantén pulsadas Mayús izquierda + Win izquierda para abrir el menú radial.
es.ConfirmUninstall=¿Quieres desinstalar %1 y eliminar sus accesos directos?%n%nSe conservarán tus ajustes y archivos personales.
es.WizardUninstalling=Desinstalando Xoop
es.UninstallStatusLabel=Se conservarán tus ajustes de %1 y tus archivos personales.
es.StatusUninstalling=Eliminando %1 y sus accesos directos…
es.UninstalledAll=Se ha desinstalado %1.%n%nSe han conservado tus ajustes y archivos personales.
es.UninstalledMost=No se han podido eliminar algunos componentes de %1.%n%nSe han conservado tus ajustes y archivos personales.
es.UninstalledAndNeedsRestart=Hay que reiniciar Windows para terminar de desinstalar %1.%n%n¿Reiniciar ahora?

ptBR.WelcomeLabel1=Boas-vindas ao Xoop
ptBR.WelcomeLabel2=Organize janelas pelo menu radial e capture ou grave a tela.
ptBR.ClickNext=O Xoop {#XoopVersion} será instalado na sua conta do Windows.
ptBR.WizardInstalling=Instalando o Xoop
ptBR.InstallingLabel=Suas configurações atuais serão mantidas.
ptBR.FinishedHeadingLabel=O Xoop está pronto
ptBR.FinishedLabel=Você pode abrir o Xoop pelo menu Iniciar.
ptBR.ClickFinish=Por padrão, segure Shift esquerdo + Win esquerdo para abrir o menu radial.
ptBR.ConfirmUninstall=Desinstalar o %1 e remover os atalhos?%n%nSuas configurações e seus arquivos pessoais serão mantidos.
ptBR.WizardUninstalling=Desinstalando o Xoop
ptBR.UninstallStatusLabel=Suas configurações do %1 e seus arquivos pessoais serão mantidos.
ptBR.StatusUninstalling=Removendo o %1 e seus atalhos…
ptBR.UninstalledAll=O %1 foi desinstalado.%n%nSuas configurações e seus arquivos pessoais foram mantidos.
ptBR.UninstalledMost=Não foi possível remover alguns componentes do %1.%n%nSuas configurações e seus arquivos pessoais foram mantidos.
ptBR.UninstalledAndNeedsRestart=É preciso reiniciar o Windows para concluir a desinstalação do %1.%n%nReiniciar agora?

it.WelcomeLabel1=Benvenuto in Xoop
it.WelcomeLabel2=Disponi le finestre con il menu radiale e acquisisci schermate o registra lo schermo.
it.ClickNext=Xoop {#XoopVersion} verrà installato per il tuo account Windows.
it.WizardInstalling=Installazione di Xoop
it.InstallingLabel=Le impostazioni esistenti verranno mantenute.
it.FinishedHeadingLabel=Xoop è pronto
it.FinishedLabel=Puoi aprire Xoop dal menu Start.
it.ClickFinish=Per impostazione predefinita, tieni premuti Maiusc sinistro + Win sinistro per aprire il menu radiale.
it.ConfirmUninstall=Disinstallare %1 e rimuovere i collegamenti?%n%nLe impostazioni e i file personali verranno mantenuti.
it.WizardUninstalling=Disinstallazione di Xoop
it.UninstallStatusLabel=Le impostazioni di %1 e i file personali verranno mantenuti.
it.StatusUninstalling=Rimozione di %1 e dei collegamenti…
it.UninstalledAll=%1 è stato disinstallato.%n%nLe impostazioni e i file personali sono stati mantenuti.
it.UninstalledMost=Non è stato possibile rimuovere alcuni componenti di %1.%n%nLe impostazioni e i file personali sono stati mantenuti.
it.UninstalledAndNeedsRestart=Per completare la disinstallazione di %1 occorre riavviare Windows.%n%nRiavviare ora?

ru.WelcomeLabel1=Добро пожаловать в Xoop
ru.WelcomeLabel2=Располагайте окна с помощью кругового меню, делайте снимки экрана и записывайте видео.
ru.ClickNext=Xoop {#XoopVersion} будет установлен для вашей учётной записи Windows.
ru.WizardInstalling=Установка Xoop
ru.InstallingLabel=Текущие настройки сохранятся.
ru.FinishedHeadingLabel=Xoop готов к работе
ru.FinishedLabel=Xoop можно открыть из меню «Пуск».
ru.ClickFinish=По умолчанию для вызова кругового меню удерживайте левый Shift + левую клавишу Win.
ru.ConfirmUninstall=Удалить %1 и его ярлыки?%n%nНастройки и личные файлы сохранятся.
ru.WizardUninstalling=Удаление Xoop
ru.UninstallStatusLabel=Настройки %1 и личные файлы сохранятся.
ru.StatusUninstalling=Удаление %1 и ярлыков…
ru.UninstalledAll=Приложение %1 удалено.%n%nНастройки и личные файлы сохранены.
ru.UninstalledMost=Не удалось удалить некоторые компоненты %1.%n%nНастройки и личные файлы сохранены.
ru.UninstalledAndNeedsRestart=Для завершения удаления %1 нужно перезагрузить Windows.%n%nПерезагрузить сейчас?

nl.WelcomeLabel1=Welkom bij Xoop
nl.WelcomeLabel2=Orden vensters met het cirkelmenu en maak schermafbeeldingen of schermopnamen.
nl.ClickNext=Xoop {#XoopVersion} wordt voor je Windows-account geïnstalleerd.
nl.WizardInstalling=Xoop installeren
nl.InstallingLabel=Je bestaande instellingen blijven behouden.
nl.FinishedHeadingLabel=Xoop is klaar voor gebruik
nl.FinishedLabel=Je kunt Xoop openen vanuit het startmenu.
nl.ClickFinish=Houd standaard de linker Shift-toets en de linker Windows-toets ingedrukt om het cirkelmenu te openen.
nl.ConfirmUninstall=%1 en de bijbehorende snelkoppelingen verwijderen?%n%nJe instellingen en persoonlijke bestanden blijven behouden.
nl.WizardUninstalling=Xoop verwijderen
nl.UninstallStatusLabel=Je instellingen voor %1 en je persoonlijke bestanden blijven behouden.
nl.StatusUninstalling=%1 en de snelkoppelingen worden verwijderd…
nl.UninstalledAll=%1 is verwijderd.%n%nJe instellingen en persoonlijke bestanden zijn behouden.
nl.UninstalledMost=Sommige onderdelen van %1 konden niet worden verwijderd.%n%nJe instellingen en persoonlijke bestanden zijn behouden.
nl.UninstalledAndNeedsRestart=Windows moet opnieuw worden gestart om %1 volledig te verwijderen.%n%nNu opnieuw starten?

pl.WelcomeLabel1=Witamy w Xoop
pl.WelcomeLabel2=Rozmieszczaj okna za pomocą menu kołowego, rób zrzuty ekranu i nagrywaj obraz.
pl.ClickNext=Xoop {#XoopVersion} zostanie zainstalowany na Twoim koncie Windows.
pl.WizardInstalling=Instalowanie Xoop
pl.InstallingLabel=Dotychczasowe ustawienia zostaną zachowane.
pl.FinishedHeadingLabel=Xoop jest gotowy
pl.FinishedLabel=Możesz otworzyć Xoop z menu Start.
pl.ClickFinish=Domyślnie przytrzymaj lewy Shift + lewy Win, aby otworzyć menu kołowe.
pl.ConfirmUninstall=Odinstalować %1 i usunąć skróty?%n%nUstawienia i pliki osobiste zostaną zachowane.
pl.WizardUninstalling=Odinstalowywanie Xoop
pl.UninstallStatusLabel=Ustawienia %1 i pliki osobiste zostaną zachowane.
pl.StatusUninstalling=Usuwanie %1 i skrótów…
pl.UninstalledAll=Odinstalowano %1.%n%nZachowano ustawienia i pliki osobiste.
pl.UninstalledMost=Nie udało się usunąć części składników %1.%n%nZachowano ustawienia i pliki osobiste.
pl.UninstalledAndNeedsRestart=Aby dokończyć odinstalowywanie %1, trzeba ponownie uruchomić system Windows.%n%nUruchomić ponownie teraz?

tr.WelcomeLabel1=Xoop’a hoş geldiniz
tr.WelcomeLabel2=Dairesel menüyle pencereleri düzenleyin, ekran görüntüsü alın veya ekranı kaydedin.
tr.ClickNext=Xoop {#XoopVersion} Windows hesabınıza kurulacak.
tr.WizardInstalling=Xoop kuruluyor
tr.InstallingLabel=Mevcut ayarlarınız korunacak.
tr.FinishedHeadingLabel=Xoop hazır
tr.FinishedLabel=Xoop’u Başlat menüsünden açabilirsiniz.
tr.ClickFinish=Varsayılan olarak dairesel menüyü açmak için sol Shift + sol Win tuşlarını basılı tutun.
tr.ConfirmUninstall=%1 ve kısayolları kaldırılsın mı?%n%nAyarlarınız ve kişisel dosyalarınız korunacak.
tr.WizardUninstalling=Xoop kaldırılıyor
tr.UninstallStatusLabel=%1 ayarlarınız ve kişisel dosyalarınız korunacak.
tr.StatusUninstalling=%1 ve kısayolları kaldırılıyor…
tr.UninstalledAll=%1 kaldırıldı.%n%nAyarlarınız ve kişisel dosyalarınız korundu.
tr.UninstalledMost=Bazı %1 bileşenleri kaldırılamadı.%n%nAyarlarınız ve kişisel dosyalarınız korundu.
tr.UninstalledAndNeedsRestart=%1 kaldırma işlemini tamamlamak için Windows yeniden başlatılmalı.%n%nŞimdi yeniden başlatılsın mı?

#if FileExists(AddBackslash(CompilerPath) + "Languages\Arabic.isl")
ar.WelcomeLabel1=مرحبًا بك في Xoop
ar.WelcomeLabel2=رتّب النوافذ بالقائمة الدائرية والتقط صورًا للشاشة أو سجّلها.
ar.ClickNext=سيُثبّت Xoop {#XoopVersion} لحسابك في Windows.
ar.WizardInstalling=جارٍ تثبيت Xoop
ar.InstallingLabel=سيتم الاحتفاظ بإعداداتك الحالية.
ar.FinishedHeadingLabel=أصبح Xoop جاهزًا
ar.FinishedLabel=يمكنك فتح Xoop من قائمة «ابدأ».
ar.ClickFinish=لفتح القائمة الدائرية، اضغط مطولًا على مفتاحي Shift وWin الأيسرين افتراضيًا.
ar.ConfirmUninstall=هل تريد إلغاء تثبيت %1 وإزالة اختصاراته؟%n%nسيتم الاحتفاظ بإعداداتك وملفاتك الشخصية.
ar.WizardUninstalling=جارٍ إلغاء تثبيت Xoop
ar.UninstallStatusLabel=سيتم الاحتفاظ بإعدادات %1 وملفاتك الشخصية.
ar.StatusUninstalling=جارٍ إزالة %1 واختصاراته…
ar.UninstalledAll=تم إلغاء تثبيت %1.%n%nتم الاحتفاظ بإعداداتك وملفاتك الشخصية.
ar.UninstalledMost=تعذرت إزالة بعض مكونات %1.%n%nتم الاحتفاظ بإعداداتك وملفاتك الشخصية.
ar.UninstalledAndNeedsRestart=يجب إعادة تشغيل Windows لإكمال إلغاء تثبيت %1.%n%nهل تريد إعادة التشغيل الآن؟
#endif

#if FileExists(AddBackslash(CompilerPath) + "Languages\Thai.isl")
th.WelcomeLabel1=ยินดีต้อนรับสู่ Xoop
th.WelcomeLabel2=จัดเรียงหน้าต่างด้วยเมนูวงกลม จับภาพหรือบันทึกหน้าจอ
th.ClickNext=ระบบจะติดตั้ง Xoop {#XoopVersion} สำหรับบัญชี Windows ของคุณ
th.WizardInstalling=กำลังติดตั้ง Xoop
th.InstallingLabel=การตั้งค่าเดิมของคุณจะยังอยู่
th.FinishedHeadingLabel=Xoop พร้อมใช้งานแล้ว
th.FinishedLabel=คุณเปิด Xoop ได้จากเมนูเริ่ม
th.ClickFinish=ตามค่าเริ่มต้น ให้กด Shift ซ้าย + Win ซ้ายค้างไว้เพื่อเปิดเมนูวงกลม
th.ConfirmUninstall=ถอนการติดตั้ง %1 และนำทางลัดออกหรือไม่%n%nการตั้งค่าและไฟล์ส่วนตัวของคุณจะยังอยู่
th.WizardUninstalling=กำลังถอนการติดตั้ง Xoop
th.UninstallStatusLabel=ระบบจะเก็บการตั้งค่า %1 และไฟล์ส่วนตัวของคุณไว้
th.StatusUninstalling=กำลังนำ %1 และทางลัดออก…
th.UninstalledAll=ถอนการติดตั้ง %1 แล้ว%n%nระบบเก็บการตั้งค่าและไฟล์ส่วนตัวของคุณไว้แล้ว
th.UninstalledMost=ไม่สามารถนำส่วนประกอบบางส่วนของ %1 ออกได้%n%nระบบเก็บการตั้งค่าและไฟล์ส่วนตัวของคุณไว้แล้ว
th.UninstalledAndNeedsRestart=ต้องเริ่ม Windows ใหม่เพื่อถอนการติดตั้ง %1 ให้เสร็จ%n%nเริ่มใหม่ตอนนี้หรือไม่
#endif

hi.WelcomeLabel1=Xoop में आपका स्वागत है
hi.WelcomeLabel2=गोलाकार मेन्यू से विंडो व्यवस्थित करें, स्क्रीनशॉट लें और स्क्रीन रिकॉर्ड करें।
hi.ClickNext=Xoop {#XoopVersion} आपके Windows खाते के लिए इंस्टॉल होगा।
hi.WizardInstalling=Xoop इंस्टॉल हो रहा है
hi.InstallingLabel=आपकी मौजूदा सेटिंग बरकरार रहेंगी।
hi.FinishedHeadingLabel=Xoop तैयार है
hi.FinishedLabel=आप स्टार्ट मेन्यू से Xoop खोल सकते हैं।
hi.ClickFinish=डिफ़ॉल्ट रूप से गोलाकार मेन्यू खोलने के लिए बायाँ Shift + बायाँ Win दबाकर रखें।
hi.ConfirmUninstall=क्या %1 को अनइंस्टॉल करके उसके शॉर्टकट हटाएँ?%n%nआपकी सेटिंग और निजी फ़ाइलें बनी रहेंगी।
hi.WizardUninstalling=Xoop अनइंस्टॉल हो रहा है
hi.UninstallStatusLabel=%1 की सेटिंग और आपकी निजी फ़ाइलें बनी रहेंगी।
hi.StatusUninstalling=%1 और उसके शॉर्टकट हटाए जा रहे हैं…
hi.UninstalledAll=%1 अनइंस्टॉल हो गया है।%n%nआपकी सेटिंग और निजी फ़ाइलें बरकरार हैं।
hi.UninstalledMost=%1 के कुछ हिस्से नहीं हटाए जा सके।%n%nआपकी सेटिंग और निजी फ़ाइलें बरकरार हैं।
hi.UninstalledAndNeedsRestart=%1 को पूरी तरह अनइंस्टॉल करने के लिए Windows को रीस्टार्ट करना होगा।%n%nअभी रीस्टार्ट करें?

id.WelcomeLabel1=Selamat datang di Xoop
id.WelcomeLabel2=Atur jendela dengan menu radial, ambil tangkapan layar, atau rekam layar.
id.ClickNext=Xoop {#XoopVersion} akan dipasang untuk akun Windows Anda.
id.WizardInstalling=Memasang Xoop
id.InstallingLabel=Pengaturan Anda akan dipertahankan.
id.FinishedHeadingLabel=Xoop siap digunakan
id.FinishedLabel=Anda dapat membuka Xoop dari menu Mulai.
id.ClickFinish=Secara default, tekan dan tahan Shift kiri + Win kiri untuk membuka menu radial.
id.ConfirmUninstall=Hapus %1 dan pintasannya?%n%nPengaturan dan berkas pribadi Anda akan dipertahankan.
id.WizardUninstalling=Menghapus Xoop
id.UninstallStatusLabel=Pengaturan %1 dan berkas pribadi Anda akan dipertahankan.
id.StatusUninstalling=Menghapus %1 dan pintasannya…
id.UninstalledAll=%1 telah dihapus.%n%nPengaturan dan berkas pribadi Anda tetap tersimpan.
id.UninstalledMost=Beberapa komponen %1 tidak dapat dihapus.%n%nPengaturan dan berkas pribadi Anda tetap tersimpan.
id.UninstalledAndNeedsRestart=Windows perlu dimulai ulang untuk menyelesaikan penghapusan %1.%n%nMulai ulang sekarang?

vi.WelcomeLabel1=Chào mừng bạn đến với Xoop
vi.WelcomeLabel2=Sắp xếp cửa sổ bằng menu tròn, chụp ảnh hoặc quay màn hình.
vi.ClickNext=Xoop {#XoopVersion} sẽ được cài đặt cho tài khoản Windows của bạn.
vi.WizardInstalling=Đang cài đặt Xoop
vi.InstallingLabel=Các thiết lập hiện tại của bạn sẽ được giữ lại.
vi.FinishedHeadingLabel=Xoop đã sẵn sàng
vi.FinishedLabel=Bạn có thể mở Xoop từ menu Bắt đầu.
vi.ClickFinish=Theo mặc định, nhấn giữ Shift trái + Win trái để mở menu tròn.
vi.ConfirmUninstall=Gỡ cài đặt %1 và xóa các lối tắt?%n%nCác thiết lập và tệp cá nhân của bạn sẽ được giữ lại.
vi.WizardUninstalling=Đang gỡ cài đặt Xoop
vi.UninstallStatusLabel=Các thiết lập của %1 và tệp cá nhân của bạn sẽ được giữ lại.
vi.StatusUninstalling=Đang xóa %1 và các lối tắt…
vi.UninstalledAll=Đã gỡ cài đặt %1.%n%nCác thiết lập và tệp cá nhân của bạn đã được giữ lại.
vi.UninstalledMost=Không thể xóa một số thành phần của %1.%n%nCác thiết lập và tệp cá nhân của bạn đã được giữ lại.
vi.UninstalledAndNeedsRestart=Bạn cần khởi động lại Windows để hoàn tất việc gỡ cài đặt %1.%n%nKhởi động lại ngay?
