export function Logo({ className }: { className?: string }) {
  return (
    <svg viewBox="437 331 667 297" className={className} role="img" aria-label="Veyra">
      <defs>
        <linearGradient id="veyra-left" x1="0" y1="1" x2="0.7" y2="0.1">
          <stop offset="0.2" stopColor="#1fa56b" />
          <stop offset="1" stopColor="#6be545" />
        </linearGradient>
        <linearGradient id="veyra-right" x1="0.2" y1="1" x2="0.7" y2="0">
          <stop offset="0" stopColor="#62e843" />
          <stop offset="0.7" stopColor="#a0fb37" />
        </linearGradient>
      </defs>
      <path
        fill="url(#veyra-left)"
        d="M437 331H625Q649 331 667 353L862 590Q867 597 877 600Q858 627 833 627H718Q692 627 676 605Q560 465 437 331Z"
      />
      <path
        fill="url(#veyra-right)"
        d="M788 444L868 352Q886 331 911 331H1104L911 548Q891 567 870 548Z"
      />
    </svg>
  );
}
