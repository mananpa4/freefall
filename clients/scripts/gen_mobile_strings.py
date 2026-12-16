"""The phone apps' texts, one table for Android (res/values*/strings.xml) and
iOS (*.lproj/Localizable.strings).

    python clients/scripts/gen_mobile_strings.py           write the files
    python clients/scripts/gen_mobile_strings.py --check   fail when they differ
"""

from __future__ import annotations

import sys
from pathlib import Path
from xml.sax.saxutils import escape

CLIENTS = Path(__file__).resolve().parents[1]
LANGS = ("en", "es", "zh", "hi", "ar", "fr", "pt", "ru", "ja", "de")

# Android and iOS keep only what they use; a text not translated yet would
# fail the length check below.
TEXTS: dict[str, tuple[str, ...]] = {
    "service_about": (
        "Freefall sees your screen and the names of the controls on it only while it works on a request of yours. "
        "That goes to the AI model you set. In Drive mode it also taps and types for you. "
        "Stop it with Stop, or with volume down twice.",
        "Freefall ve tu pantalla y los nombres de sus controles solo mientras trabaja en algo que le pediste. "
        "Eso se envía al modelo de IA que configures. En el modo Conducir también toca y escribe por ti. "
        "Detenlo con Detener o pulsando dos veces bajar volumen.",
        "Freefall 只在处理你的请求时查看屏幕和控件名称，并发送给你设置的 AI 模型。"
        "在“驾驶”模式下，它还会替你点击和输入。点“停止”或连按两次音量减键即可停止。",
        "Freefall आपकी स्क्रीन और उस पर मौजूद बटनों के नाम केवल तब देखता है जब वह आपके किसी अनुरोध पर काम कर रहा हो। "
        "यह जानकारी आपके चुने हुए AI मॉडल को भेजी जाती है। ड्राइव मोड में यह आपके लिए टैप और टाइप भी करता है। "
        "रोकने के लिए रोकें दबाएँ या आवाज़ कम करने का बटन दो बार दबाएँ।",
        "يرى Freefall شاشتك وأسماء عناصر التحكم فيها فقط أثناء عمله على طلب منك. "
        "يُرسل ذلك إلى نموذج الذكاء الاصطناعي الذي حددته. في وضع القيادة ينقر ويكتب نيابة عنك أيضًا. "
        "أوقفه بزر إيقاف أو بالضغط مرتين على خفض الصوت.",
        "Freefall voit votre écran et le nom de ses commandes uniquement pendant qu'il traite une de vos demandes. "
        "Ces données vont au modèle d'IA que vous avez choisi. En mode Conduite, il touche et écrit aussi pour vous. "
        "Arrêtez-le avec Arrêter, ou en appuyant deux fois sur volume bas.",
        "O Freefall vê sua tela e os nomes dos controles somente enquanto trabalha em um pedido seu. "
        "Isso vai para o modelo de IA que você configurou. No modo Dirigir, ele também toca e digita por você. "
        "Pare com Parar ou apertando duas vezes o botão de diminuir volume.",
        "Freefall видит экран и названия элементов на нём, только пока выполняет ваш запрос. "
        "Эти данные уходят выбранной вами модели ИИ. В режиме «Управление» он также нажимает и печатает за вас. "
        "Чтобы остановить, нажмите «Стоп» или дважды кнопку уменьшения громкости.",
        "Freefall が画面と操作部品の名前を見るのは、あなたの依頼に取り組んでいる間だけです。"
        "その内容は設定した AI モデルに送られます。操作モードでは、代わりにタップや入力も行います。"
        "「停止」または音量を下げるボタンの 2 回押しで止まります。",
        "Freefall sieht deinen Bildschirm und die Namen der Bedienelemente nur, während es an deiner Anfrage arbeitet. "
        "Das geht an das KI-Modell, das du eingestellt hast. Im Modus Steuern tippt und schreibt es auch für dich. "
        "Mit Stopp oder zweimal Leiser hältst du es an.",
    ),
    "drive_about": (
        "Drive mode taps and types on this phone for you. It asks before risky steps such as sending, "
        "deleting or paying, but it can make mistakes. Turn it on?",
        "El modo Conducir toca y escribe en este teléfono por ti. Pregunta antes de pasos arriesgados, como enviar, "
        "borrar o pagar, pero puede equivocarse. ¿Activarlo?",
        "“驾驶”模式会替你在这部手机上点击和输入。发送、删除或付款等有风险的步骤会先询问你，但它可能出错。要开启吗？",
        "ड्राइव मोड इस फ़ोन पर आपके लिए टैप और टाइप करता है। भेजने, मिटाने या भुगतान जैसे जोखिम वाले कदमों से पहले यह पूछता है, "
        "पर इससे गलती हो सकती है। चालू करें?",
        "وضع القيادة ينقر ويكتب على هذا الهاتف نيابة عنك. يسألك قبل الخطوات الخطرة مثل الإرسال أو الحذف أو الدفع، "
        "لكنه قد يخطئ. هل تريد تشغيله؟",
        "Le mode Conduite touche et écrit sur ce téléphone pour vous. Il demande avant les étapes risquées, comme "
        "envoyer, supprimer ou payer, mais il peut se tromper. L'activer ?",
        "O modo Dirigir toca e digita neste telefone por você. Ele pergunta antes de passos arriscados, como enviar, "
        "apagar ou pagar, mas pode errar. Ativar?",
        "Режим «Управление» нажимает и печатает на этом телефоне за вас. Перед рискованными шагами, такими как "
        "отправка, удаление или оплата, он спрашивает, но может ошибаться. Включить?",
        "操作モードは、このスマートフォンで代わりにタップや入力を行います。送信、削除、支払いなど危険な手順の前には確認しますが、"
        "間違えることもあります。オンにしますか？",
        "Der Modus Steuern tippt und schreibt auf diesem Telefon für dich. Vor riskanten Schritten wie Senden, "
        "Löschen oder Bezahlen fragt er, kann sich aber irren. Einschalten?",
    ),
    "turn_on": (
        "Turn on Freefall", "Activar Freefall", "开启 Freefall", "Freefall चालू करें", "تشغيل Freefall",
        "Activer Freefall", "Ativar o Freefall", "Включить Freefall", "Freefall をオンにする", "Freefall einschalten",
    ),
    "request_hint": (
        "What should it do?", "¿Qué quieres que haga?", "要它做什么？", "इसे क्या करना है?", "ماذا تريد أن يفعل؟",
        "Que doit-il faire ?", "O que ele deve fazer?", "Что нужно сделать?", "何をしますか？", "Was soll es tun?",
    ),
    "start": (
        "Start", "Empezar", "开始", "शुरू करें", "ابدأ", "Démarrer", "Começar", "Начать", "開始", "Start",
    ),
    "speak": (
        "Speak", "Hablar", "说话", "बोलें", "تحدث", "Parler", "Falar", "Говорить", "話す", "Sprechen",
    ),
    "mode": (
        "Mode", "Modo", "模式", "मोड", "الوضع", "Mode", "Modo", "Режим", "モード", "Modus",
    ),
    "mode_dry_run": (
        "Dry run: plans, does nothing", "Simulación: planea, no hace nada", "演练：只规划，不操作",
        "अभ्यास: योजना बनाता है, कुछ करता नहीं", "تجربة: يخطط ولا ينفذ شيئًا", "Essai : planifie, ne fait rien",
        "Simulação: planeja, não faz nada", "Проба: планирует, ничего не делает", "試行：計画だけで何もしない",
        "Probelauf: plant, tut nichts",
    ),
    "mode_guide": (
        "Guide: explains and points", "Guía: explica y señala", "向导：讲解并指出位置", "गाइड: समझाता और दिखाता है",
        "إرشاد: يشرح ويشير", "Guide : explique et montre", "Guia: explica e aponta",
        "Подсказки: объясняет и показывает", "ガイド：説明して場所を示す", "Anleitung: erklärt und zeigt",
    ),
    "mode_drive": (
        "Drive: taps and types for you", "Conducir: toca y escribe por ti", "驾驶：替你点击和输入",
        "ड्राइव: आपके लिए टैप और टाइप करता है", "قيادة: ينقر ويكتب نيابة عنك", "Conduite : touche et écrit pour vous",
        "Dirigir: toca e digita por você", "Управление: нажимает и печатает за вас", "操作：代わりにタップや入力をする",
        "Steuern: tippt und schreibt für dich",
    ),
    "model": (
        "AI model and your API key", "Modelo de IA y tu clave de API", "AI 模型和你的 API 密钥",
        "AI मॉडल और आपकी API कुंजी", "نموذج الذكاء الاصطناعي ومفتاح API الخاص بك", "Modèle d'IA et votre clé API",
        "Modelo de IA e sua chave de API", "Модель ИИ и ваш ключ API", "AI モデルと API キー",
        "KI-Modell und dein API-Schlüssel",
    ),
    "model_hint": (
        "vendor:model", "proveedor:modelo", "供应商:模型", "प्रदाता:मॉडल", "المزوّد:النموذج", "fournisseur:modèle",
        "fornecedor:modelo", "поставщик:модель", "提供元:モデル", "anbieter:modell",
    ),
    "key_hint": (
        "API key (kept encrypted on this phone)", "Clave de API (guardada cifrada en este teléfono)",
        "API 密钥（加密保存在本机）", "API कुंजी (इसी फ़ोन पर एन्क्रिप्ट रहती है)", "مفتاح API (يُحفظ مشفرًا على هذا الهاتف)",
        "Clé API (chiffrée sur ce téléphone)", "Chave de API (criptografada neste telefone)",
        "Ключ API (хранится зашифрованным на телефоне)", "API キー（この端末に暗号化して保存）",
        "API-Schlüssel (verschlüsselt auf diesem Telefon)",
    ),
    "save": (
        "Save", "Guardar", "保存", "सहेजें", "حفظ", "Enregistrer", "Salvar", "Сохранить", "保存", "Speichern",
    ),
    "saved": (
        "Saved", "Guardado", "已保存", "सहेजा गया", "تم الحفظ", "Enregistré", "Salvo", "Сохранено", "保存しました",
        "Gespeichert",
    ),
    "need_model": (
        "Set a model and its API key first", "Primero configura un modelo y su clave de API",
        "请先设置模型及其 API 密钥", "पहले मॉडल और उसकी API कुंजी सेट करें", "حدد النموذج ومفتاح API أولًا",
        "Choisissez d'abord un modèle et sa clé API", "Primeiro configure um modelo e a chave de API",
        "Сначала укажите модель и её ключ API", "先にモデルと API キーを設定してください",
        "Stelle zuerst ein Modell und seinen API-Schlüssel ein",
    ),
    "no_speech": (
        "This phone has no speech recognition", "Este teléfono no tiene reconocimiento de voz", "这部手机没有语音识别",
        "इस फ़ोन में वाक् पहचान नहीं है", "لا يوجد تعرّف على الكلام في هذا الهاتف",
        "Ce téléphone n'a pas de reconnaissance vocale", "Este telefone não tem reconhecimento de voz",
        "На телефоне нет распознавания речи", "この端末には音声認識がありません",
        "Dieses Telefon hat keine Spracherkennung",
    ),
    "privacy": (
        "Your request, screenshots and control names go to the model you set, and to nobody else.",
        "Tu petición, las capturas y los nombres de los controles van al modelo que configures y a nadie más.",
        "你的请求、截图和控件名称只会发送给你设置的模型。",
        "आपका अनुरोध, स्क्रीनशॉट और बटनों के नाम केवल आपके चुने मॉडल को जाते हैं, किसी और को नहीं।",
        "يذهب طلبك ولقطات الشاشة وأسماء العناصر إلى النموذج الذي حددته فقط.",
        "Votre demande, les captures et les noms des commandes vont au modèle choisi, et à personne d'autre.",
        "Seu pedido, as capturas e os nomes dos controles vão para o modelo configurado e para mais ninguém.",
        "Запрос, снимки экрана и названия элементов уходят только выбранной модели.",
        "依頼、スクリーンショット、部品の名前は、設定したモデルにだけ送られます。",
        "Deine Anfrage, Screenshots und Namen der Elemente gehen an das eingestellte Modell und an niemanden sonst.",
    ),
    "working": (
        "Working…", "Trabajando…", "正在处理…", "काम चल रहा है…", "جارٍ العمل…", "En cours…", "Trabalhando…",
        "Работаю…", "作業中…", "Arbeitet…",
    ),
    "stop": (
        "Stop", "Detener", "停止", "रोकें", "إيقاف", "Arrêter", "Parar", "Стоп", "停止", "Stopp",
    ),
    "ask": (
        "Allow this step?", "¿Permitir este paso?", "允许这一步吗？", "यह कदम करने दें?", "هل تسمح بهذه الخطوة؟",
        "Autoriser cette étape ?", "Permitir este passo?", "Разрешить этот шаг?", "この手順を許可しますか？",
        "Diesen Schritt erlauben?",
    ),
    "yes": (
        "Yes", "Sí", "是", "हाँ", "نعم", "Oui", "Sim", "Да", "はい", "Ja",
    ),
    "no": (
        "No", "No", "否", "नहीं", "لا", "Non", "Não", "Нет", "いいえ", "Nein",
    ),
    "pick": (
        "Choose a screenshot", "Elegir una captura", "选择截图", "स्क्रीनशॉट चुनें", "اختر لقطة شاشة",
        "Choisir une capture", "Escolher uma captura", "Выбрать снимок экрана", "スクリーンショットを選ぶ",
        "Screenshot wählen",
    ),
    "ios_about": (
        "iOS lets no app control another one. Choose a screenshot, ask, and Freefall shows you where to tap.",
        "iOS no deja que una app controle otra. Elige una captura, pregunta y Freefall te muestra dónde tocar.",
        "iOS 不允许应用控制其他应用。选择一张截图并提问，Freefall 会告诉你点哪里。",
        "iOS किसी ऐप को दूसरे ऐप को चलाने नहीं देता। स्क्रीनशॉट चुनें, पूछें, और Freefall दिखाएगा कि कहाँ टैप करना है।",
        "لا يسمح iOS لتطبيق بالتحكم في تطبيق آخر. اختر لقطة شاشة واسأل، وسيريك Freefall أين تنقر.",
        "iOS ne laisse aucune app en contrôler une autre. Choisissez une capture, demandez, et Freefall montre où toucher.",
        "O iOS não deixa um app controlar outro. Escolha uma captura, pergunte, e o Freefall mostra onde tocar.",
        "iOS не разрешает одному приложению управлять другим. Выберите снимок, спросите, и Freefall покажет, куда нажать.",
        "iOS ではアプリが他のアプリを操作できません。スクリーンショットを選んで質問すると、タップする場所を示します。",
        "iOS lässt keine App eine andere steuern. Wähle einen Screenshot, frage, und Freefall zeigt, wo du tippen musst.",
    ),
}  # fmt: skip

IOS = {
    "request_hint", "start", "stop", "model", "model_hint", "key_hint", "save", "need_model", "working", "pick",
    "ios_about",
}  # fmt: skip
ANDROID = set(TEXTS) - {"pick", "ios_about"}


def android(lang: int) -> str:
    rows = []
    for key, texts in TEXTS.items():
        if key in ANDROID:
            text = escape(texts[lang]).replace("\\", "\\\\").replace("'", "\\'").replace('"', '\\"')
            rows.append(f'    <string name="{key}">{text}</string>\n')
    head = '<?xml version="1.0" encoding="utf-8"?>\n<!-- Written by clients/scripts/gen_mobile_strings.py. -->\n'
    return head + "<resources>\n" + "".join(rows) + "</resources>\n"


def ios(lang: int) -> str:
    rows = []
    for key, texts in TEXTS.items():
        if key in IOS:
            text = texts[lang].replace("\\", "\\\\").replace('"', '\\"')
            rows.append(f'"{key}" = "{text}";\n')
    return "/* Written by clients/scripts/gen_mobile_strings.py. */\n" + "".join(rows)


def files() -> dict[Path, str]:
    out = {}
    for key, texts in TEXTS.items():
        if len(texts) != len(LANGS) or not all(texts):
            raise SystemExit(f"{key}: {len(texts)} texts for {len(LANGS)} languages")
    for i, lang in enumerate(LANGS):
        values = "values" if lang == "en" else f"values-{lang}"
        out[CLIENTS / "android/app/src/main/res" / values / "strings.xml"] = android(i)
        lproj = "zh-Hans" if lang == "zh" else lang
        out[CLIENTS / "ios/Freefall" / f"{lproj}.lproj" / "Localizable.strings"] = ios(i)
    return out


def main() -> int:
    stale = []
    for path, text in files().items():
        if "--check" in sys.argv:
            if not path.exists() or path.read_text(encoding="utf-8") != text:
                stale.append(str(path.relative_to(CLIENTS)))
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8", newline="\n")
    if stale:
        print("run clients/scripts/gen_mobile_strings.py:", *stale, sep="\n  ")
    return 1 if stale else 0


if __name__ == "__main__":
    sys.exit(main())
