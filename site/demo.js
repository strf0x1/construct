const sessions = {
    hub: [
        "Check last night’s backup on every machine.",
        "↳ peer.send  mini, nas, pi",
        "I’ve asked mini to verify the archive, nas to check disk space and pi to inspect the backup timer.",
    ],
    mini: [
        "Verify the newest archive.",
        "✓ bash  gzip -t latest.tar.gz",
        "The archive passed its integrity check.",
    ],
    nas: [
        "Check space on the backup volume.",
        "✓ bash  df -h /backups",
        "There’s 412 GB free. That’s enough for another full backup.",
    ],
    pi: [
        "Did the backup timer fire?",
        "✓ bash  systemctl list-timers",
        "The timer ran at 02:00. The next run is scheduled for tomorrow at 02:00.",
    ],
};
const log = document.querySelector("#log");
const choices = document.querySelector("#choices");
for (const [name, lines] of Object.entries(sessions)) {
    const button = document.createElement("button");
    button.textContent = name;
    choices.append(button);
    button.onclick = () => {
        for (const item of choices.children)
            item.setAttribute("aria-pressed", item === button);
        log.replaceChildren(
            ...lines.map((line) => {
                const row = document.createElement("div");
                row.textContent = line;
                return row;
            }),
            document.createElement("hr"),
        );
    };
}
// Run the sample once when it comes into view. Never rotate away from
// a peer the visitor selected.
choices.firstChild.click();
const demoEntry = new IntersectionObserver(
    ([entry]) => {
        if (!entry.isIntersecting) return;
        log.classList.add("ready");
        demoEntry.disconnect();
    },
    { threshold: 0.35 },
);
demoEntry.observe(log);
const copy = document.querySelector("#copy");
copy.onclick = async () => {
    const code = document.querySelector("code");
    try {
        await navigator.clipboard.writeText(code.innerText);
        copy.textContent = "Copied";
        copy.classList.add("confirmed");
    } catch {
        window.getSelection().selectAllChildren(code);
        copy.textContent = "Select & copy";
    }
    setTimeout(() => {
        copy.classList.remove("confirmed");
        copy.textContent = "Copy";
    }, 2200);
};

const picker = document.querySelector("dialog");
const switcher = document.querySelector("#switcher");
switcher.onclick = () => picker.showModal();
for (const [index, tab] of Array.from(choices.children).entries()) {
    const option = document.createElement("button");
    option.textContent = [
        "Local hub",
        "mini / Mac mini",
        "nas / Storage",
        "pi / Raspberry Pi",
    ][index];
    picker.append(option);
    option.onclick = () => {
        picker.close();
        tab.click();
        tab.focus();
    };
}
document.addEventListener("keydown", (event) => {
    if (
        event.ctrlKey &&
        event.key.toLowerCase() === "g" &&
        document.querySelector(".terminal").getBoundingClientRect().bottom >
            0 &&
        document.querySelector(".terminal").getBoundingClientRect().top <
            innerHeight
    ) {
        event.preventDefault();
        if (picker.open) picker.close();
        else picker.showModal();
    }
});

const theme = document.querySelector("#theme");
theme.value = document.documentElement.dataset.theme;
theme.onchange = () => {
    document.documentElement.dataset.theme = theme.value;
    const url = new URL(location.href);
    url.searchParams.set("theme", theme.value);
    history.replaceState(null, "", url);
};
