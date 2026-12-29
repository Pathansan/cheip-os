"""Check USB2 gadget routing and PM8998 voltages in the experimental DTB."""
import subprocess
import sys


def verify(path):
    def read(node, prop, fmt="s"):
        return subprocess.check_output(["fdtget", "-t", fmt, path, node, prop], text=True).strip()

    def symbol(name):
        return read("/__symbols__", name)

    def expect(node, prop, value, fmt="s"):
        actual = read(node, prop, fmt)
        if actual != value:
            raise ValueError(f"{node} {prop}: expected {value}, got {actual}")

    controller = symbol("usb_1_dwc3")
    phy = symbol("usb_1_hsphy")
    expect(symbol("usb_1"), "status", "okay")
    expect(controller, "dr_mode", "peripheral")
    expect(controller, "maximum-speed", "high-speed")
    expect(controller, "phy-names", "usb2-phy")
    expect(controller, "phys", read(phy, "phandle", "x"), "x")
    expect(phy, "status", "okay")
    expect(symbol("usb_1_qmpphy"), "status", "disabled")
    expect(symbol("usb_2"), "status", "disabled")
    for supply, number, voltage in [
        ("vdd", 1, 880000),
        ("vdda-pll", 12, 1800000),
        ("vdda-phy-dpdm", 24, 3088000),
    ]:
        rail = symbol(f"vreg_l{number}a")
        pmic, name = rail.rsplit("/", 1)
        if name != f"ldo{number}":
            raise ValueError(f"Wrong PMIC rail {rail}")
        expect(pmic, "compatible", "qcom,pm8998-rpmh-regulators")
        expect(phy, supply + "-supply", read(rail, "phandle", "x"), "x")
        for bound in ("min", "max"):
            expect(rail, f"regulator-{bound}-microvolt", str(voltage), "u")
    print("USB2 peripheral routing and three PM8998 supplies verified")


if __name__ == "__main__":
    verify(sys.argv[1])
