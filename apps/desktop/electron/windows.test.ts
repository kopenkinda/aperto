import { describe, expect, it } from "vitest";
import { programsIn, steamValues, wrapperEnvironment } from "./windows";

describe("Steam manifests", () => {
  it("reads app manifests and library folders, including Windows paths", () => {
    const manifest = steamValues(
      '"AppState"\n{\n\t"appid"\t\t"2225070"\n\t"name"\t\t"Trackmania"\n\t"StateFlags"\t\t"1030"\n\t"installdir"\t\t"Trackmania"\n}\n',
    );
    expect(manifest.get("appid")).toEqual(["2225070"]);
    expect(manifest.get("stateflags")).toEqual(["1030"]);
    expect(Number(manifest.get("stateflags")![0]) & 4).toBe(4);
    const folders = steamValues(
      '"libraryfolders"\n{\n\t"0"\n\t{\n\t\t"path"\t\t"C:\\\\Program Files (x86)\\\\Steam"\n\t}\n\t"1"\n\t{\n\t\t"path"\t\t"D:\\\\SteamLibrary"\n\t}\n}\n',
    );
    expect(folders.get("path")).toEqual(["C:\\Program Files (x86)\\Steam", "D:\\SteamLibrary"]);
  });
});

describe("Windows programs", () => {
  it("finds the processes running from a game's folder, under any of its drive letters", () => {
    const processes = [
      "  812 /Applications/CrossOver.app/winewrapper.exe --run -- /Users/dk/Games/My Game/Game.exe",
      "  901 Y:\\Games\\My Game\\Game.exe ",
      "  902 Y:\\Games\\My Game\\UnityCrashHandler64.exe --attach 316 549064704",
      "  903 Y:\\Games\\My Game 2\\Game.exe",
      "  904 C:\\windows\\system32\\services.exe",
    ].join("\n");
    expect(
      programsIn(processes, ["y:\\Games\\My Game\\", "z:\\Users\\dk\\Games\\My Game\\"]),
    ).toEqual([901, 902]);
  });
});

describe("Sikarugir wrappers", () => {
  it("hands the game to the batch file as Windows paths with each argument quoted", () => {
    expect(
      wrapperEnvironment(
        "/Games/ゲーム 100%",
        "/Games/ゲーム 100%/Game.exe",
        ["-x", "a & b"],
        "/Aperto/status",
      ),
    ).toEqual({
      APERTO_FOLDER: "Z:\\Games\\ゲーム 100%",
      APERTO_PROGRAM: "Z:\\Games\\ゲーム 100%\\Game.exe",
      APERTO_ARGUMENTS: '"-x" "a & b"',
      APERTO_STATUS: "Z:\\Aperto\\status",
    });
    expect(() => wrapperEnvironment("/G", "/G/Game.exe", ['say "hi"'], "/s")).toThrow(
      /double quote/,
    );
  });
});
