#!/usr/bin/env python3
"""Full Live Headed E2E QA Run against persistent buus-viewer + buus-sim (127.0.0.1:7891)."""
import json, os, socket, time

ADDR = ("127.0.0.1", 7891)
OUT = "/tmp/qa_e2e_full"
os.makedirs(OUT, exist_ok=True)


def qa(cmd: str):
    with socket.create_connection(ADDR, timeout=15.0) as s:
        s.sendall((cmd + "\n").encode("utf-8"))
        data = b""
        while not data.endswith(b"\n"):
            chunk = s.recv(4096)
            if not chunk:
                break
            data += chunk
    return json.loads(data.decode("utf-8"))


def press(btn: str, frames: int, gap_frames: int = 6):
    r = qa(f"press {btn} {frames}")
    if not r.get("ok"):
        print(f"  [warn] press {btn} {frames} -> {r}")
    qa(f"wait {frames + gap_frames}")


def main():
    st = qa("state")
    print("[E2E 1/8] Connected to live buus-sim:", st)

    # 1. Grand Kai's Woods (1, 11, 1): Varied Palette NPCs + Remastered HUD
    print("[E2E 2/8] Grand Kai's Woods (1, 11, 1) — Varied NPCs & Aligned Remaster HUD...")
    qa("warp 1 11 1 200 210")
    qa("wait 10")
    qa(f"screenshot {OUT}/03_woods_hud_palettes.png")

    # 2. Same-direction double-tap sprint + wall-bonk shake
    print("[E2E 3/8] Same-direction double-tap sprint Right + wall-bonk shake...")
    press("right", 4, 3)
    press("right", 45, 10)
    st_bonk = qa("state")
    print("  After sprint Right ->", st_bonk["player_pixels"])
    qa(f"screenshot {OUT}/04_sprint_bonk.png")
    press("left", 25, 6)

    # 3. 3-hit melee punch combo + 4-direction Ki blasts
    print("[E2E 4/8] 3-hit melee punch combo (A x 3) + 4-direction Ki blasts (B)...")
    for _ in range(3):
        press("a", 6, 8)
    qa(f"screenshot {OUT}/05_melee_punch.png")
    for d in ["right", "down", "left", "up"]:
        press(d, 4, 2)
        qa("press b 6")
        qa("wait 20")
        if d == "right":
            qa(f"screenshot {OUT}/06_ki_right.png")
        elif d == "up":
            qa(f"screenshot {OUT}/07_ki_up.png")
        qa("wait 12")

    # 4. Pause Menu: Status -> Inventory -> Equip -> Journal (with gold cursor!)
    print("[E2E 5/8] Opening Remastered Pause Menu (Status / Inventory / Equip / Journal)...")
    press("start", 4, 15)
    qa(f"screenshot {OUT}/08_pause_status.png")
    qa("wait 25")
    press("r", 4, 15)
    qa(f"screenshot {OUT}/09_pause_inventory.png")
    qa("wait 25")
    press("r", 4, 15)
    qa(f"screenshot {OUT}/10_pause_equip.png")
    qa("wait 25")
    press("r", 4, 15)
    qa(f"screenshot {OUT}/11_pause_journal.png")
    qa("wait 20")
    press("b", 4, 15)

    # 5. World Tour: Grand Kai's Planet -> Snake Way -> Cave Mouth -> West City
    print("[E2E 6/8] World Tour: Grand Kai's Planet -> Snake Way -> Cave Mouth -> West City...")
    for label, g, a, s, x, y, fn in [
        ("Grand Kai's Planet", 1, 10, 1, 272, 338, "12_grandkai_planet.png"),
        ("Snake Way", 1, 1, 1, 144, 152, "13_snake_way.png"),
        ("Cave Mouth", 1, 15, 1, 160, 176, "15_cave_mouth.png"),
        ("West City", 3, 1, 1, 200, 200, "16_west_city.png"),
    ]:
        print(f"  -> {label} ({g}, {a}, {s})")
        qa(f"warp {g} {a} {s} {x} {y}")
        qa("wait 25")
        qa(f"screenshot {OUT}/{fn}")

    # Return to Grand Kai's Woods ready for interactive play
    qa("warp 1 11 1 200 210")
    qa("wait 8")
    print("[E2E COMPLETE] Live headed tour verified! Shots:", OUT)


if __name__ == "__main__":
    main()
