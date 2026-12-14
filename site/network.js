// Isometric coordinates. Each device is drawn around its footprint's center.
const ink = "var(--outline,#252620)",
    surface = "var(--surface,#fffef9)",
    shade = "var(--shade,#d6d6cc)",
    signalColor = "var(--signal,#ff4a10)";
let art =
    '<g stroke="' +
    ink +
    '" stroke-width="1.6" stroke-linejoin="round" fill="' +
    surface +
    '">';
function path(d, fill = "none", attrs = "") {
    art += '<path d="' + d + '" fill="' + fill + '" ' + attrs + "/>";
}
function rect(x, y, w, h, color = ink, r = 1, attrs = 'stroke="none"') {
    art +=
        '<rect x="' +
        x +
        '" y="' +
        y +
        '" width="' +
        w +
        '" height="' +
        h +
        '" rx="' +
        r +
        '" fill="' +
        color +
        '" ' +
        attrs +
        "/>";
}
function group(transform, draw) {
    art += '<g transform="' + transform + '">';
    draw();
    art += "</g>";
}
function plane(x, y, z, face, draw) {
    const matrix = { top: "1 .5 -1 .5", front: "1 .5 0 1", side: "-1 .5 0 1" }[
        face
    ];
    group(
        "matrix(" + matrix + " " + (x - y) + " " + ((x + y) / 2 - z) + ")",
        draw,
    );
}
function box(
    x,
    y,
    z,
    w,
    d,
    h,
    top = surface,
    front = shade,
    side = "var(--side,#aaa99f)",
) {
    const panel = (a, b, c, f, width, height, color) =>
        plane(a, b, c, f, () => rect(0, 0, width, height, color, 1, ""));
    panel(x, y + d, z + h, "front", w, h, front);
    panel(x + w, y, z + h, "side", d, h, side);
    panel(x, y, z + h, "top", w, d, top);
}
function repeat(n, draw) {
    for (let i = 0; i < n; i++) draw(i);
}
function light(x, y) {
    rect(x, y, 5, 3, signalColor, 1, 'stroke="none" class="led"');
}
function device(x, y, w, d, draw) {
    group("translate(" + x + " " + y + ")", () => {
        plane(-w / 2 + 4, -d / 2 + 4, -5, "top", () =>
            rect(0, 0, w, d, ink, 3, 'opacity=".16" stroke="none"'),
        );
        draw();
    });
}
function label(x, y, name, hub = false) {
    group("translate(" + x + " " + y + ")", () => {
        const w = name.length * 8 + 36;
        rect(
            -w / 2,
            -13,
            w,
            26,
            hub ? signalColor : surface,
            4,
            'stroke="' + (hub ? signalColor : ink) + '" stroke-width="1"',
        );
        rect(-w / 2 + 9, -3, 6, 6, hub ? surface : signalColor, 3);
        art +=
            '<text x="7" y="4" stroke="none" fill="' +
            (hub ? surface : ink) +
            '" font-family="Mono,monospace" font-size="12" font-weight="600" text-anchor="middle">' +
            name +
            "</text>";
    });
}
// Stagger the three links. Each comet occupies 22% of its path, like
// the TUI rule. The path continues under the machines at both ends.
const routes = [
    "M103 180v53l192 96",
    "M510 163v58L295 329",
    "M295 329l154 77 62-31",
];
routes.forEach((route, index) => {
    path(
        route,
        "none",
        'stroke="var(--signal,#ff4a10)" stroke-width="2" stroke-dasharray="4 4"',
    );
    art += '<g class="packet" style="--delay:' + -1.25 * index + 's">';
    repeat(8, (i) => {
        const strength = (i + 1) / 8;
        path(
            route,
            "none",
            `class="flow" pathLength="100" stroke="currentColor"
            opacity="${strength ** 1.6}" stroke-width="${2 + 2 * strength}"
            stroke-dasharray="0 ${3 * i} 2.25 ${147.75 - 3 * i}"`,
        );
    });
    art += "</g>";
});
// Compact desktop
device(103, 169, 78, 78, () => {
    box(-36, -36, 0, 72, 72, 6, ink, ink, ink);
    box(-39, -39, 5, 78, 78, 27);
    plane(-39, 39, 32, "front", () => {
        rect(9, 12, 9, 4);
        rect(22, 12, 9, 4);
        light(65, 12);
    });
    plane(39, -39, 32, "side", () =>
        repeat(21, (i) => rect(6 + 3.2 * i, 19, 1.5, 5)),
    );
    plane(-8, -8, 32, "top", () =>
        repeat(3, (i) => rect(i * 6, 0, 4, 16, ink)),
    );
});
label(103, 78, "mini");
// Four-bay storage
device(510, 165, 81, 99, () => {
    box(-40, -49, 0, 81, 99, 101);
    plane(-40, 50, 101, "front", () => {
        rect(5, 6, 71, 77);
        repeat(4, (i) => {
            const x = 8 + 17 * i;
            rect(x, 9, 14, 71, shade);
            rect(x + 3, 13, 8, 46, ink);
            repeat(10, (j) => rect(x + 4, 16 + 4 * j, 6, 1, shade));
            rect(x + 3, 65, 8, 9);
            light(x + 4, 67);
        });
        rect(8, 90, 14, 4);
        light(65, 90);
    });
    plane(41, -49, 101, "side", () =>
        repeat(23, (i) => rect(10 + i * 3.5, 60, 1.5, 31)),
    );
    plane(-40, -49, 101, "top", () =>
        repeat(14, (i) => rect(16 + i * 3.7, 11, 1.4, 20)),
    );
});
label(548, 249, "nas");
// Single-board computer
device(516, 388, 91, 63, () => {
    box(-45, -31, 0, 91, 63, 5, "var(--side,#60615b)", ink);
    repeat(18, (i) => box(-40 + i * 3.5, -29, 5, 2, 5, 7, surface, shade, ink));
    box(-17, -13, 5, 26, 25, 5, ink);
    repeat(6, (i) => box(-16 + i * 4, -12, 10, 2, 22, 4, shade));
    repeat(3, (i) => box(28, -29 + i * 21, 5, 22, 17, 15));
    plane(50, -29, 20, "side", () =>
        repeat(3, (i) => rect(i * 21 + 2, 3, 13, 10, ink)),
    );
    repeat(3, (i) => box(-38 + 20 * i, 22, 5, 13, 12, 6));
    box(-37, -8, 5, 12, 20, 2, ink);
    plane(16, 20, 6, "top", () => light(0, 0));
});
label(516, 464, "pi");
// Hub keyboard, trackpad and upright display
device(295, 329, 148, 102, () => {
    box(-74, -51, 0, 148, 102, 9);
    plane(74, -51, 9, "side", () => {
        rect(55, 3, 10, 3);
        rect(70, 3, 14, 3);
    });
    plane(-74, -51, 9, "top", () => {
        rect(7, 10, 134, 52, shade, 3, "");
        repeat(5, (j) =>
            repeat(13, (i) => rect(10 + 10 * i, 13 + 8 * j, 8, 6)),
        );
        rect(42, 53, 66, 6);
        rect(50, 68, 48, 28, surface, 2, 'stroke-width="1"');
    });
    box(-74, -53, 9, 148, 5, 103, shade, ink, shade);
    plane(-74, -48, 112, "front", () => {
        rect(5, 5, 138, 92, "#30312e");
        rect(9, 9, 130, 84, "#171815");
        repeat(3, (i) => rect(13 + 6 * i, 13, 3, 3, i ? shade : signalColor));
        repeat(7, (i) => {
            rect(15, 25 + i * 8, 4, 3, signalColor);
            rect(
                23,
                25 + i * 8,
                [45, 24, 50, 33, 27, 54, 22][i],
                3,
                i % 3 ? "var(--outline,#d6d6cc)" : "var(--accent)",
            );
        });
        repeat(3, (i) =>
            path(
                "M88 " + (39 + i * 9) + "l19 -10 19 10 -19 10Z",
                signalColor,
                'stroke="#171815" stroke-width="2"',
            ),
        );
        rect(15, 82, 7, 6, signalColor, 0, 'class="led"');
    });
});
label(295, 438, "hub · local", true);
document.querySelector("#network").innerHTML = art + "</g>";
const motion = document.querySelector("#motion");
const preference = matchMedia("(prefers-reduced-motion: reduce)");
function pause(stopped) {
    document.documentElement.classList.toggle("paused", stopped);
    motion.textContent = stopped ? "▷ Play" : "Ⅱ Pause";
    motion.onclick = () => pause(!stopped);
}
pause(preference.matches);
preference.onchange = () => pause(preference.matches);
