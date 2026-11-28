import type { ChangeEvent } from "react";

interface GlassSliderProps {
  id: string;
  label: string;
  value: number;
  disabled?: boolean;
  tone?: "amber" | "cyan";
  compact?: boolean;
  onChange: (value: number) => void;
}

export function GlassSlider({
  id,
  label,
  value,
  disabled = false,
  tone = "amber",
  compact = false,
  onChange,
}: GlassSliderProps) {
  const clamped = Math.max(0, Math.min(100, value));
  const fillColor =
    tone === "amber"
      ? "bg-[#F0B44C]"
      : "bg-[#7EC8E3]";

  const handleChange = (e: ChangeEvent<HTMLInputElement>) => {
    onChange(Number(e.target.value));
  };

  return (
    <div
      className={`relative flex items-center ${compact ? "h-5" : "h-6"} ${
        disabled ? "opacity-40 pointer-events-none" : ""
      }`}
    >
      {/* Track background */}
      <div
        className={`w-full rounded-full overflow-hidden bg-white/[0.11] ${
          compact ? "h-1.5" : "h-2"
        }`}
      >
        {/* Composite-only scaleX fill respecting LTR/RTL inline start */}
        <div
          className={`h-full w-full rounded-full origin-left rtl:origin-right ${fillColor}`}
          style={{ transform: `scaleX(${clamped / 100})` }}
        />
      </div>

      {/* Native accessible range input layered on top */}
      <input
        id={id}
        type="range"
        min={0}
        max={100}
        step={1}
        value={clamped}
        disabled={disabled}
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={clamped}
        aria-valuetext={`${clamped}%`}
        onChange={handleChange}
        className={`peekaboo-range absolute inset-0 w-full h-full cursor-pointer ${
          tone === "cyan" ? "peekaboo-range--cyan" : ""
        } ${compact ? "peekaboo-range--compact" : ""}`}
      />
    </div>
  );
}
