@extends('layouts.app')
{{-- comment --}}
<div @class(['a' => $x]) class="p {{ $y }}">
  @if (count($items) > 0)
    {{ $user->name ?? 'none' }} {!! $html !!}
  @endif
  mail me@example.com
</div>
@php
  $a = 1;
@endphp
